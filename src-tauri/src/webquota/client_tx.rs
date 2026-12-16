#[cfg(test)]
use crate::security::approval::ApprovalDecision;
use crate::security::approval::{
    ApprovalGate, ApprovalKind, ApprovalRequest, PlanApprovalBinding, PlanApprovalReceipt,
    PlanReceiptError, VerifiedApprovalFacts,
};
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
    #[inline(never)]
    fn from_owned(
        code: FusionErrorCode,
        message: String,
        retryable: bool,
        local_action: String,
    ) -> Self {
        Self {
            code,
            message,
            retryable,
            local_action,
        }
    }

    pub fn new(
        code: FusionErrorCode,
        message: impl Into<String>,
        retryable: bool,
        local_action: impl Into<String>,
    ) -> Self {
        Self::from_owned(code, message.into(), retryable, local_action.into())
    }
}

#[inline(never)]
pub(crate) fn ferr(
    code: FusionErrorCode,
    message: &str,
    retryable: bool,
    local_action: &str,
) -> FusionError {
    FusionError::from_owned(
        code,
        message.to_string(),
        retryable,
        local_action.to_string(),
    )
}

#[inline(never)]
pub(crate) fn ferr_d(
    code: FusionErrorCode,
    prefix: &str,
    err: &dyn fmt::Display,
    retryable: bool,
    local_action: &str,
) -> FusionError {
    FusionError::from_owned(
        code,
        format!("{}: {}", prefix, err),
        retryable,
        local_action.to_string(),
    )
}

#[inline(never)]
pub(crate) fn ferr_u(prefix: &str, err: &dyn fmt::Display) -> FusionError {
    ferr_d(FusionErrorCode::Unavailable, prefix, err, false, "check_disk")
}

#[inline(never)]
pub(crate) fn ferr_c(prefix: &str, err: &dyn fmt::Display) -> FusionError {
    ferr_d(FusionErrorCode::Conflict, prefix, err, false, "review_conflict")
}

#[inline(never)]
fn ferr_rec(prefix: &str, err: &dyn fmt::Display) -> FusionError {
    ferr_d(FusionErrorCode::RecoveryRequired, prefix, err, false, "review_conflict")
}

#[inline(never)]
fn ferr_review(code: FusionErrorCode, msg: &str) -> FusionError {
    ferr(code, msg, false, "review_conflict")
}

#[inline(never)]
fn ferr_retry(code: FusionErrorCode, msg: &str) -> FusionError {
    ferr(code, msg, false, "retry_later")
}

#[inline(never)]
fn ferr_preview(code: FusionErrorCode, msg: &str) -> FusionError {
    ferr(code, msg, false, "re_preview")
}

#[inline(never)]
pub(crate) fn fmt_err(prefix: &str, err: &dyn fmt::Display) -> String {
    format!("{}: {}", prefix, err)
}

#[inline(never)]
pub(crate) fn build_local_http_client(
    connect_secs: u64,
    timeout_secs: u64,
) -> Result<reqwest::Client, String> {
    let mut b = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(connect_secs));
    if timeout_secs > 0 {
        b = b.timeout(Duration::from_secs(timeout_secs));
    }
    b.build().map_err(|e| fmt_err("初始化本地 HTTP 客户端失败", &e))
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
            _ => Err(ferr(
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
            .map_err(|e| ferr(FusionErrorCode::Unavailable, &e, false, "check_target"))?;
        Ok(Self::from_connections_path(target, &conn))
    }

    pub fn validate_restricted_targets(&self) -> Result<(), FusionError> {
        let kind = self.target.allowlisted_kind();
        for p in [&self.connections_path, &self.slots_path] {
            RestrictedTarget::resolve_client_config(p, kind)
                .map_err(|e| ferr_d(FusionErrorCode::Untrusted, "目标路径未通过安全路径校验", &e, false, "check_client_path"))?;
        }
        Ok(())
    }
}

#[inline(never)]
pub(crate) fn verify_app_window_origin(
    label: &str,
    url_str: &str,
    is_dev: bool,
    allow_main: bool,
    denied_msg: &str,
    origin_err_code: FusionErrorCode,
) -> Result<(), FusionError> {
    let expected_paths: &[&str] = match label {
        "dashboard" => &["/dashboard.html"],
        "main" if allow_main => &["/index.html", "/"],
        _ => {
            return Err(ferr(
                FusionErrorCode::Denied,
                denied_msg,
                false,
                if allow_main { "open_panel_or_dashboard" } else { "open_dashboard" },
            ));
        }
    };

    let parsed = reqwest::Url::parse(url_str.trim())
        .map_err(|_| ferr(origin_err_code, "调用来源 URL 无效，已拒绝执行", false, "reload_window"))?;

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ferr(
            origin_err_code,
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
        return Err(ferr(
            origin_err_code,
            "拒绝来自非随包本地页面的敏感请求",
            false,
            "reload_window",
        ));
    }

    if !expected_paths.contains(&parsed.path()) {
        return Err(ferr(
            origin_err_code,
            "当前页面路径与预期内置页面不匹配",
            false,
            "reload_window",
        ));
    }

    Ok(())
}

#[inline(never)]
pub(crate) fn verify_app_command_window(
    window: &tauri::WebviewWindow,
    allow_main: bool,
    denied_msg: &str,
    origin_err_code: FusionErrorCode,
) -> Result<(), FusionError> {
    let label = window.label();
    let url = window.url().map_err(|_| {
        ferr(
            origin_err_code,
            "无法读取调用窗口来源地址，已拒绝执行",
            false,
            "reload_window",
        )
    })?;
    verify_app_window_origin(
        label,
        url.as_str(),
        cfg!(debug_assertions),
        allow_main,
        denied_msg,
        origin_err_code,
    )
}

/// Validates caller window label ∈ `{"dashboard", "main"}` and URL origin matches
/// the bundled local application page (`dashboard.html` / `index.html`).
pub fn verify_window_label_and_url(
    label: &str,
    url_str: &str,
    is_dev: bool,
) -> Result<(), FusionError> {
    verify_app_window_origin(
        label,
        url_str,
        is_dev,
        true,
        "当前窗口无权修改外部客户端配置",
        FusionErrorCode::Untrusted,
    )
}

pub fn verify_client_command_window(window: &tauri::WebviewWindow) -> Result<(), FusionError> {
    verify_app_command_window(
        window,
        true,
        "当前窗口无权修改外部客户端配置",
        FusionErrorCode::Untrusted,
    )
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

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    crate::crypto_util::sha256_hex(bytes)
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
    let mut h = crate::crypto_util::sha256_context();
    h.update(target.as_str().as_bytes());
    h.update(b"\0");
    h.update(profile_name.as_bytes());
    h.update(b"\0");
    h.update(parent_id.as_bytes());
    h.update(b"\0");
    h.update(names_digest.as_bytes());
    let digest = crate::crypto_util::hex_encode(h.finish().as_ref());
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
    crate::crypto_util::dpapi_protect(plaintext)
        .map_err(|e| ferr_d(FusionErrorCode::Unavailable, "DPAPI 加密状态数据失败", &e, false, "retry_later"))
}

#[cfg(windows)]
fn dpapi_unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, FusionError> {
    crate::crypto_util::dpapi_unprotect(ciphertext)
        .map_err(|e| ferr_c("DPAPI 解密状态数据失败（可能已损坏或跨用户）", &e))
}

#[inline(never)]
fn protect_state_bytes(plaintext: &[u8]) -> Result<Vec<u8>, FusionError> {
    #[cfg(windows)]
    let (scheme, payload_bytes) = ("dpapi-v1", dpapi_protect(plaintext)?);
    #[cfg(not(windows))]
    let (scheme, payload_bytes) = ("b64-v1", plaintext.to_vec());

    let env = ProtectedEnvelope {
        version: 1,
        scheme: scheme.to_string(),
        payload: base64::engine::general_purpose::STANDARD.encode(payload_bytes),
    };
    serde_json::to_vec(&env)
        .map_err(|e| ferr_d(FusionErrorCode::Unavailable, "序列化状态信封失败", &e, false, "retry_later"))
}

#[inline(never)]
fn unprotect_state_bytes(raw: &[u8]) -> Result<Vec<u8>, FusionError> {
    let env: ProtectedEnvelope = serde_json::from_slice(raw)
        .map_err(|e| ferr_d(FusionErrorCode::Conflict, "状态信封损坏或格式无效", &e, false, "review_conflict"))?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&env.payload)
        .map_err(|e| ferr_d(FusionErrorCode::Conflict, "状态密文编码损坏", &e, false, "review_conflict"))?;
    match env.scheme.as_str() {
        #[cfg(windows)]
        "dpapi-v1" => dpapi_unprotect(&decoded),
        #[cfg(not(windows))]
        "b64-v1" => Ok(decoded),
        other => Err(ferr_c("不支持的状态保护方案", &other)),
    }
}

#[inline(never)]
fn write_protected_json_bytes(
    path: &Path,
    plain_res: Result<Vec<u8>, serde_json::Error>,
) -> Result<(), FusionError> {
    let plain = plain_res
        .map_err(|e| ferr_d(FusionErrorCode::Unavailable, "序列化状态失败", &e, false, "retry_later"))?;
    let enc = protect_state_bytes(&plain)?;
    write_private_atomic(path, &enc)
}

#[inline(never)]
fn read_protected_bytes(
    path: &Path,
    err_code: FusionErrorCode,
    prefix: &str,
) -> Result<Vec<u8>, FusionError> {
    let raw = fs::read(path).map_err(|e| ferr_d(err_code, prefix, &e, false, "review_conflict"))?;
    unprotect_state_bytes(&raw)
}

#[inline(never)]
fn read_file_sha256_opt(
    path: &Path,
    err_code: FusionErrorCode,
    prefix: &str,
) -> Result<Option<String>, FusionError> {
    if !path.exists() {
        return Ok(None);
    }
    let bytes = fs::read(path).map_err(|e| ferr_d(err_code, prefix, &e, false, "check_disk"))?;
    Ok(Some(sha256_hex(&bytes)))
}

fn allowlisted_kind_static(kind: &str) -> &'static str {
    if kind == "antigravity_lab" {
        "antigravity_lab"
    } else {
        "antigravity_original"
    }
}

fn ensure_private_dir(dir: &Path) -> Result<(), FusionError> {
    fs::create_dir_all(dir)
        .map_err(|e| ferr_u("创建私有状态目录失败", &e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

#[inline(never)]
fn write_atomic_core(
    parent: &Path,
    stage: &Path,
    dest: &Path,
    data: &[u8],
) -> Result<(), FusionError> {
    let _ = parent;
    let res = (|| -> Result<(), FusionError> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(stage)
            .map_err(|e| ferr_u("创建暂存文件失败", &e))?;
        f.write_all(data)
            .map_err(|e| ferr_u("写入暂存文件失败", &e))?;
        f.sync_all()
            .map_err(|e| ferr_u("刷新暂存文件失败", &e))?;
        drop(f);
        replace_file_same_volume_unchecked(stage, dest)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(stage);
    }
    res
}

fn write_private_atomic(dest: &Path, data: &[u8]) -> Result<(), FusionError> {
    let parent = dest
        .parent()
        .ok_or_else(|| ferr(FusionErrorCode::Unavailable, "目标状态路径缺少父目录", false, "check_disk"))?;
    ensure_private_dir(parent)?;
    let name = dest.file_name().and_then(|s| s.to_str()).unwrap_or("state");
    let stage = parent.join(format!(".{}.tmp-{}", name, uuid::Uuid::new_v4().simple()));
    write_atomic_core(parent, &stage, dest, data)
}

#[inline(never)]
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
            .map_err(|e| ferr_d(FusionErrorCode::Busy, "原子替换目标文件失败", &e, true, "close_client_and_retry"))?;
        } else {
            unsafe {
                MoveFileExW(
                    PCWSTR(stage_w.as_ptr()),
                    PCWSTR(dest_w.as_ptr()),
                    MOVEFILE_WRITE_THROUGH,
                )
            }
            .map_err(|e| ferr_d(FusionErrorCode::Busy, "原子创建目标文件失败", &e, true, "retry_later"))?;
        }
        Ok(())
    }
    #[cfg(unix)]
    {
        fs::rename(stage, dest)
            .map_err(|e| ferr_d(FusionErrorCode::Busy, "原子替换目标文件失败", &e, true, "retry_later"))?;
        if let Some(parent) = dest.parent() {
            if let Ok(dir_file) = File::open(parent) {
                let _ = dir_file.sync_all();
            }
        }
        Ok(())
    }
    #[cfg(not(any(windows, unix)))]
    {
        fs::rename(stage, dest)
            .map_err(|e| ferr_d(FusionErrorCode::Unavailable, "替换目标文件失败", &e, false, "retry_later"))
    }
}

pub fn atomic_replace_client_file(
    dest: &Path,
    allowlisted_kind: &'static str,
    data: &[u8],
) -> Result<(), FusionError> {
    let checked = RestrictedTarget::resolve_client_config(dest, allowlisted_kind)
        .map_err(|e| ferr_d(FusionErrorCode::Untrusted, "拒绝写入不受信任路径", &e, false, "check_client_path"))?;
    let target = checked.as_path();
    let parent = target
        .parent()
        .ok_or_else(|| ferr(FusionErrorCode::Unavailable, "客户端配置路径缺少父目录", false, "check_client_path"))?;
    if !parent.is_dir() {
        return Err(ferr(FusionErrorCode::Unavailable, "客户端配置目录不存在", false, "check_client_installed"));
    }
    let name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("config.json");
    let stage = parent.join(format!(".{}.lh-stage-{}", name, uuid::Uuid::new_v4().simple()));
    write_atomic_core(parent, &stage, target, data)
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
        let file = opts.open(path)
            .map_err(|e| ferr_u("打开锁文件失败", &e))?;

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
                        return Err(ferr(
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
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
    RecoveryRequired,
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
    managed_entries: Vec<ManagedEntrySnapshot>,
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
            return Err(ferr(
                FusionErrorCode::UnknownOutcome,
                "simulated crash",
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
        let plain = read_protected_bytes(&p, FusionErrorCode::Conflict, "读取所有权账本失败")?;
        let ledger: OwnerLedger = serde_json::from_slice(&plain)
            .map_err(|e| ferr_c("解析所有权账本失败", &e))?;
        Ok(Some(ledger))
    }

    fn save_owner_ledger(&self, ledger: &OwnerLedger) -> Result<(), FusionError> {
        write_protected_json_bytes(&self.owner_path(&ledger.target_id), serde_json::to_vec(ledger))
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
        let entries = fs::read_dir(&tx_root)
            .map_err(|e| ferr_u("扫描未结事务目录失败", &e))?;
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
            let journal_plain = read_protected_bytes(&journal_file, FusionErrorCode::RecoveryRequired, "读取恢复日志失败")?;
            let mut journal: TxJournal = serde_json::from_slice(&journal_plain)
                .map_err(|e| ferr_rec("解析恢复日志失败", &e))?;

            if matches!(
                journal.stage,
                TxStage::Committed | TxStage::RolledBack | TxStage::Conflict
            ) {
                report.already_settled += 1;
                continue;
            }

            let plan_plain = read_protected_bytes(&plan_file, FusionErrorCode::RecoveryRequired, "读取事务计划失败")?;
            let plan: TxActionPlan = serde_json::from_slice(&plan_plain)
                .map_err(|e| ferr_rec("解析事务计划失败", &e))?;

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
                save_tx_journal(&journal_file, &mut journal, TxStage::RolledBack, "recovered_before_apply")?;
                report.rolled_back += 1;
                continue;
            }

            // Applying or Verified -> check each file against old_sha256 / new_sha256
            let mut has_third_party_drift = false;
            for m in &plan.mutations {
                let current_hash = read_file_sha256_opt(&m.path, FusionErrorCode::RecoveryRequired, "恢复检查读取文件失败")?;
                if current_hash != m.old_sha256 && current_hash != m.new_sha256 {
                    has_third_party_drift = true;
                    break;
                }
            }

            if has_third_party_drift {
                save_tx_journal(&journal_file, &mut journal, TxStage::Conflict, "recovery_frozen_third_party_drift")?;
                report.conflicts += 1;
                continue;
            }

            for m in plan.mutations.iter().rev() {
                cleanup_stage_files_for(&m.path);
                let kind_static = allowlisted_kind_static(&m.allowlisted_kind);
                match &m.before_state {
                    BeforeFileState::Bytes(orig) => {
                        let needs_restore = if m.path.exists() {
                            fs::read(&m.path).map(|c| c != *orig).unwrap_or(true)
                        } else {
                            true
                        };
                        if needs_restore {
                            if let Err(err) = atomic_replace_client_file(&m.path, kind_static, orig) {
                                let _ = save_tx_journal(
                                    &journal_file,
                                    &mut journal,
                                    TxStage::RecoveryRequired,
                                    "recovery_rollback_failed",
                                );
                                return Err(ferr(
                                    FusionErrorCode::RecoveryRequired,
                                    &format!("未结事务回滚写入失败，需人工核查恢复: {}", err.message),
                                    false,
                                    "review_conflict",
                                ));
                            }
                        }
                    }
                    BeforeFileState::Absent => {
                        if m.path.is_file() {
                            let _ = RestrictedTarget::resolve_client_config(&m.path, kind_static)
                                .map_err(|e| ferr_d(FusionErrorCode::Untrusted, "恢复删除受限检查失败", &e, false, "review_conflict"))?;
                            if let Err(e) = fs::remove_file(&m.path) {
                                let _ = save_tx_journal(
                                    &journal_file,
                                    &mut journal,
                                    TxStage::RecoveryRequired,
                                    "recovery_delete_failed",
                                );
                                return Err(ferr_rec("未结事务清理新增文件失败", &e));
                            }
                        }
                    }
                }
            }

            save_tx_journal(&journal_file, &mut journal, TxStage::RolledBack, "recovered_rolled_back")?;
            report.rolled_back += 1;
        }

        Ok(report)
    }

    /// Read-only health inspection of encrypted `owners/<targetId>.json` and
    /// `tx/<txId>/journal.enc` for item 12 of the 12-item check.
    pub fn inspect_health_flags(&self) -> (bool, bool) {
        let mut drift_or_conflict = false;
        let mut foreign_owner = false;

        let owners_dir = self.owners_dir();
        if let Ok(entries) = fs::read_dir(&owners_dir) {
            for ent in entries.flatten() {
                let p = ent.path();
                if p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("json") {
                    match read_protected_bytes(&p, FusionErrorCode::Conflict, "读取所有权账本")
                        .and_then(|plain| {
                            serde_json::from_slice::<OwnerLedger>(&plain)
                                .map_err(|e| ferr_c("解析所有权账本", &e))
                        }) {
                        Ok(ledger) => {
                            if ledger
                                .foreign_owner_tag
                                .as_deref()
                                .is_some_and(|s| !s.trim().is_empty())
                            {
                                foreign_owner = true;
                            }
                        }
                        Err(_) => {
                            drift_or_conflict = true;
                        }
                    }
                }
            }
        }

        let tx_root = self.tx_dir();
        if let Ok(entries) = fs::read_dir(&tx_root) {
            for ent in entries.flatten() {
                let dir = ent.path();
                if !dir.is_dir() {
                    continue;
                }
                let journal_file = dir.join("journal.enc");
                if !journal_file.is_file() {
                    continue;
                }
                match read_protected_bytes(
                    &journal_file,
                    FusionErrorCode::RecoveryRequired,
                    "读取事务日志",
                )
                .and_then(|plain| {
                    serde_json::from_slice::<TxJournal>(&plain)
                        .map_err(|e| ferr_rec("解析事务日志", &e))
                }) {
                    Ok(journal) => {
                        if matches!(journal.stage, TxStage::Conflict | TxStage::RecoveryRequired) {
                            drift_or_conflict = true;
                        }
                    }
                    Err(_) => {
                        drift_or_conflict = true;
                    }
                }
            }
        }

        (drift_or_conflict, foreign_owner)
    }

    #[cfg(test)]
    pub fn seed_encrypted_foreign_owner_for_test(&self, target_id: &str, foreign_tag: &str) {
        let ledger = OwnerLedger {
            version: 1,
            target_id: target_id.to_string(),
            foreign_owner_tag: Some(foreign_tag.to_string()),
            ..OwnerLedger::default()
        };
        let path = self.owners_dir().join(format!("{}.json", target_id));
        let _ = fs::create_dir_all(self.owners_dir());
        let _ = write_protected_json_bytes(&path, serde_json::to_vec(&ledger));
    }

    pub fn build_approval_binding(
        &self,
        plan_id: &str,
    ) -> Result<(ApprovalRequest, PlanApprovalBinding, String), FusionError> {
        let now_ms = now_unix_ms_i64();
        let plan = {
            let mut guard = self.pending_plans.lock().unwrap_or_else(|p| p.into_inner());
            let Some(existing) = guard.get(plan_id) else {
                return Err(ferr(
                    FusionErrorCode::StaleEpoch,
                    "客户端配置预览计划不存在或已失效，请重新预览",
                    false,
                    "re_preview",
                ));
            };
            if now_ms > existing.expires_at_unix_ms {
                guard.remove(plan_id);
                return Err(ferr(
                    FusionErrorCode::StaleEpoch,
                    "客户端配置预览计划已过期，请重新预览",
                    false,
                    "re_preview",
                ));
            }
            existing.clone()
        };

        let request_id = format!("client-tx-{}", uuid::Uuid::new_v4().simple());
        let masked_diff = plan
            .preview
            .changes
            .iter()
            .map(|c| format!("[{}] {}: {}", c.target_alias, c.relative_label, c.masked_diff))
            .collect::<Vec<_>>()
            .join("\n");
        let files_preview = vec![plan.target_paths.connections_path.to_string_lossy().into_owned()];
        let action_title = match plan.action {
            ClientAction::Repair => "修复历史残留",
            ClientAction::Attach => "一键接入",
            ClientAction::Update => "更新接入",
            ClientAction::Withdraw => "安全撤回",
        };
        let title = format!("{} {} 客户端配置", action_title, plan.target.folder_name());
        let detail = if masked_diff.is_empty() {
            format!("将对 {} 执行受管配置变更。", plan.target.folder_name())
        } else {
            masked_diff.clone()
        };

        let req = ApprovalRequest {
            id: request_id.clone(),
            workspace_id: format!("client:{}", plan.target.as_str()),
            kind: ApprovalKind::FileWrite,
            title,
            detail: detail.clone(),
            diff_preview: Some(masked_diff.clone()),
            allow_session_grant: false,
            allow_similar_prefix: None,
            editable_command: None,
            ai_reason: None,
            verified_facts: VerifiedApprovalFacts {
                action_label: "客户端受管配置单次审批".to_string(),
                files_preview,
                total_files: plan.preview.change_count.max(1),
                risk_level: RiskLevel::Red,
                risk_reason: detail,
                raw_command: None,
                raw_diff: Some(masked_diff),
            },
            fingerprint: None,
        };

        let binding = PlanApprovalBinding {
            plan_id: plan.plan_id,
            plan_digest: plan.plan_digest,
            instance_id: plan.instance_id,
            epoch: plan.epoch,
            expires_at_unix_ms: plan.expires_at_unix_ms,
        };

        Ok((req, binding, request_id))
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
                return Err(ferr_d(
                    FusionErrorCode::ForeignOwner,
                    "客户端配置当前由外部实例托管，禁止双写",
                    foreign,
                    false,
                    "disconnect_foreign_owner",
                ));
            }
            if !ledger.owner_instance_id.is_empty()
                && ledger.owner_instance_id != self.instance_id
                && matches!(action, ClientAction::Attach | ClientAction::Update)
            {
                return Err(ferr(
                    FusionErrorCode::ForeignOwner,
                    "客户端配置归属于另一个活跃智枢实例，已拒绝双写",
                    false,
                    "disconnect_foreign_owner",
                ));
            }
        }
        if let Some(ref lm) = legacy_manifest {
            if let Some(ref foreign) = lm.foreign_owner {
                return Err(ferr_d(
                    FusionErrorCode::ForeignOwner,
                    "检测到外部独立版声明了该配置所有权，禁止双写",
                    foreign,
                    false,
                    "disconnect_foreign_owner",
                ));
            }
        }
        if let Some(rr) = route_ref {
            if rr.trim_start().starts_with("foreign:") {
                return Err(ferr(
                    FusionErrorCode::ForeignOwner,
                    "外部独立版正在占用目标客户端配置，禁止双写",
                    false,
                    "disconnect_foreign_owner",
                ));
            }
        }

        if !paths.connections_path.is_file() {
            return Err(ferr(
                FusionErrorCode::Unavailable,
                "没有找到该软件的模型配置",
                false,
                "check_client_installed",
            ));
        }

        let conn_raw = fs::read(&paths.connections_path)
            .map_err(|e| ferr_d(FusionErrorCode::Unavailable, "读取模型配置失败", &e, false, "check_disk"))?;
        let snapshot_token = sha256_hex(&conn_raw);

        if let Some(expected) = expected_snapshot_token
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if expected != snapshot_token {
                return Err(ferr(
                    FusionErrorCode::Drift,
                    "配置文件在预览后已发生变化，请重新预览后再试",
                    false,
                    "re_preview",
                ));
            }
        }

        let (entries, conn_fmt) = parse_json_array_with_format(&conn_raw).map_err(map_slots_err)?;

        let slots_raw_opt = if paths.slots_path.is_file() {
            Some(
                fs::read(&paths.slots_path)
                    .map_err(|e| ferr_d(FusionErrorCode::Unavailable, "读取槽位配置失败", &e, false, "check_disk"))?,
            )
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
                    ferr(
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
            fs::read(&paths.connections_path)
                .map_err(|e| ferr_u("读取模型配置失败", &e))?
        } else if candidates.is_empty() {
            return Err(ferr(
                FusionErrorCode::Unavailable,
                "没有找到该软件的模型配置",
                false,
                "check_client_installed",
            ));
        } else {
            Vec::new()
        };

        if candidates.is_empty() {
            return Ok(self.make_noop_plan(
                paths,
                &target_id,
                ClientAction::Withdraw,
                self.current_epoch(),
                now_unix_ms_i64() + PLAN_TTL_MS,
                CommitOutcomeState::NoChange,
                false,
                0,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                &sha256_hex(&conn_raw),
                Vec::new(),
            ));
        }

        let (_, latest_backup) = candidates.pop().expect("non-empty candidates");
        let backup_bytes = fs::read(&latest_backup)
            .map_err(|e| ferr_u("读取旧版备份失败", &e))?;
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
        let mut plan = self.make_active_plan(
            paths,
            &target_id,
            ClientAction::Withdraw,
            self.current_epoch(),
            now_unix_ms_i64() + PLAN_TTL_MS,
            vec![SanitizedChange {
                action: "withdraw".to_string(),
                target_alias: paths.target.folder_name().to_string(),
                relative_label: "model-connections.json".to_string(),
                masked_diff: "整份恢复为历史旧版备份".to_string(),
            }],
            0,
            CommitOutcomeState::Applied,
            0,
            &sha256_hex(&conn_raw),
            mutations,
            None,
            Vec::new(),
        );
        plan.legacy_backup_only = true;
        plan.legacy_restore_source = Some(latest_backup);
        let mut guard = self.pending_plans.lock().unwrap_or_else(|p| p.into_inner());
        guard.insert(plan.plan_id.clone(), plan.clone());
        Ok(plan)
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn make_base_plan(
        &self,
        paths: &ClientTargetPaths,
        target_id: &str,
        action: ClientAction,
        epoch: u64,
        expires_at: i64,
        outcome_if_no_change: CommitOutcomeState,
        legacy_backup_only: bool,
        kept_user_count: usize,
        snapshot_token: &str,
        models_written: Vec<String>,
    ) -> PreparedClientPlan {
        PreparedClientPlan {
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
            outcome_if_no_change,
            legacy_backup_only,
            legacy_restore_source: None,
            revert_to_remove: Vec::new(),
            revert_kept_user_count: kept_user_count,
            revert_conflicts: Vec::new(),
            snapshot_token: snapshot_token.to_string(),
            mutations: Vec::new(),
            next_owner_ledger: None,
            confirm_conflicts: Vec::new(),
            models_written,
        }
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn make_noop_plan(
        &self,
        paths: &ClientTargetPaths,
        target_id: &str,
        action: ClientAction,
        epoch: u64,
        expires_at: i64,
        outcome_if_no_change: CommitOutcomeState,
        legacy_backup_only: bool,
        kept_user_count: usize,
        revert_to_remove: Vec<String>,
        revert_conflicts: Vec<RevertConflictDetail>,
        changes: Vec<SanitizedChange>,
        snapshot_token: &str,
        models_written: Vec<String>,
    ) -> PreparedClientPlan {
        let mut p = self.make_base_plan(
            paths, target_id, action, epoch, expires_at, outcome_if_no_change,
            legacy_backup_only, kept_user_count, snapshot_token, models_written,
        );
        p.preview.conflict_count = revert_conflicts.len();
        p.preview.changes = changes;
        p.revert_to_remove = revert_to_remove;
        p.revert_conflicts = revert_conflicts;
        p
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn make_active_plan(
        &self,
        paths: &ClientTargetPaths,
        target_id: &str,
        action: ClientAction,
        epoch: u64,
        expires_at: i64,
        changes: Vec<SanitizedChange>,
        conflict_count: usize,
        outcome_if_no_change: CommitOutcomeState,
        kept_user_count: usize,
        snapshot_token: &str,
        mutations: Vec<TxFileMutation>,
        next_owner_ledger: Option<OwnerLedger>,
        models_written: Vec<String>,
    ) -> PreparedClientPlan {
        let mut p = self.make_base_plan(
            paths, target_id, action, epoch, expires_at, outcome_if_no_change,
            false, kept_user_count, snapshot_token, models_written,
        );
        p.plan_digest = compute_plan_digest(
            &p.plan_id, target_id, action, &self.instance_id, epoch, &mutations,
        );
        p.preview = PreviewPlan {
            plan_id: Some(p.plan_id.clone()),
            expires_at: Some(expires_at),
            change_count: changes.len(),
            conflict_count,
            changes,
        };
        p.mutations = mutations;
        p.next_owner_ledger = next_owner_ledger;
        p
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
        let prior_by_id = collect_prior_by_id(owner_ledger, legacy_manifest);

        let (mut cleaned_entries, removed_managed) =
            split_managed_entries(entries, evidenced_short_ids);
        let mut removed_conn_ids = Vec::with_capacity(removed_managed.len());
        for item in &removed_managed {
            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                if let Some(Some(prior)) = prior_by_id.get(id) {
                    cleaned_entries.push(prior.clone());
                }
                removed_conn_ids.push(id.to_string());
            }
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
            push_file_mutation(
                &mut mutations,
                &mut changes,
                &paths.connections_path,
                paths.target,
                "repair",
                "model-connections.json",
                conn_raw,
                next_conn_bytes.clone(),
                format!("清理 {} 条历史遗留受管连接条目", removed_conn_ids.len()),
            );
        }

        let mut next_slots_bytes_for_h1 = slots_raw_opt.map(|b| b.to_vec());
        if let Some((next_slots_bytes, _new_sha, orphan_cnt)) =
            clean_orphan_slots_bytes(&cleaned_entries, slots_parsed_opt, evidenced_short_ids)?
        {
            if let Some(slots_raw) = slots_raw_opt {
                next_slots_bytes_for_h1 = Some(next_slots_bytes.clone());
                push_file_mutation(
                    &mut mutations,
                    &mut changes,
                    &paths.slots_path,
                    paths.target,
                    "repair",
                    "native-model-slots.json",
                    slots_raw,
                    next_slots_bytes,
                    format!(
                        "清理 {} 条已确认孤儿槽位键（保留用户与外部有效槽位）",
                        orphan_cnt
                    ),
                );
            }
        }

        if mutations.is_empty() {
            return Ok(self.make_noop_plan(
                paths,
                target_id,
                ClientAction::Repair,
                epoch,
                expires_at,
                CommitOutcomeState::NoChange,
                false,
                cleaned_entries.len(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                snapshot_token,
                Vec::new(),
            ));
        }

        let mut ev_vec: Vec<String> = evidenced_short_ids.iter().cloned().collect();
        let next_ledger = build_next_ledger(
            target_id,
            &self.instance_id,
            owner_ledger,
            true,
            sha256_hex(&next_conn_bytes),
            next_conn_bytes,
            next_slots_bytes_for_h1.as_deref().map(sha256_hex),
            next_slots_bytes_for_h1,
            Vec::new(),
            &mut ev_vec,
        );

        Ok(self.make_active_plan(
            paths,
            target_id,
            ClientAction::Repair,
            epoch,
            expires_at,
            changes,
            0,
            CommitOutcomeState::Applied,
            cleaned_entries.len(),
            snapshot_token,
            mutations,
            Some(next_ledger),
            Vec::new(),
        ))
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
        let mut prior_by_id = collect_prior_by_id(owner_ledger, legacy_manifest);

        let (kept_entries, existing_managed) = split_managed_entries(entries, evidenced_short_ids);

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

        let has_prior_to_restore = managed_entries.iter().any(|r| r.prior_entry.is_some());
        let (h1_conn_bytes, h1_conn_sha) = if existing_managed.is_empty() && !has_prior_to_restore {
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

        if slots_raw_opt.is_some() {
            if let Some((clean_bytes, clean_sha, _)) =
                clean_orphan_slots_bytes(&kept_entries, slots_parsed_opt, evidenced_short_ids)?
            {
                h1_slots_bytes = Some(clean_bytes);
                h1_slots_sha = Some(clean_sha);
            } else if let Some(ledger) = owner_ledger {
                if ledger.h1_slots_bytes.is_some() {
                    h1_slots_bytes = ledger.h1_slots_bytes.clone();
                    h1_slots_sha = ledger.h1_slots_sha256.clone();
                }
            }
        }

        if entries_unchanged && ledger_synced {
            return Ok(self.make_noop_plan(
                paths,
                target_id,
                action,
                epoch,
                expires_at,
                CommitOutcomeState::NoChange,
                false,
                kept_entries.len(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                snapshot_token,
                chosen_models,
            ));
        }

        if !entries_unchanged {
            let next_conn_bytes =
                render_json_with_format(&next_entries, conn_fmt).map_err(map_slots_err)?;
            push_file_mutation(
                &mut mutations,
                &mut changes,
                &paths.connections_path,
                paths.target,
                action.as_str(),
                "model-connections.json",
                conn_raw,
                next_conn_bytes,
                format!(
                    "写入 {} 个网页额度模型至 {}（保留 {} 项已有配置，密钥已脱敏）",
                    chosen_models.len(),
                    clean_base,
                    kept_entries.len()
                ),
            );
        } else {
            changes.push(SanitizedChange {
                action: action.as_str().to_string(),
                target_alias: paths.target.folder_name().to_string(),
                relative_label: "owners".to_string(),
                masked_diff: "同步所有权账本与清洁基准 H1".to_string(),
            });
        }

        let mut ev_vec: Vec<String> = evidenced_short_ids.iter().cloned().collect();
        let next_ledger = build_next_ledger(
            target_id,
            &self.instance_id,
            owner_ledger,
            owner_ledger.is_some_and(|l| l.legacy_repaired),
            h1_conn_sha,
            h1_conn_bytes,
            h1_slots_sha,
            h1_slots_bytes,
            managed_entries,
            &mut ev_vec,
        );

        Ok(self.make_active_plan(
            paths,
            target_id,
            action,
            epoch,
            expires_at,
            changes,
            0,
            CommitOutcomeState::Applied,
            kept_entries.len(),
            snapshot_token,
            mutations,
            Some(next_ledger),
            chosen_models,
        ))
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
            lm.managed_entries.clone()
        } else {
            return Ok(self.make_noop_plan(
                paths,
                target_id,
                ClientAction::Withdraw,
                epoch,
                expires_at,
                CommitOutcomeState::NoChange,
                !legacy_backups.is_empty(),
                entries.len(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                snapshot_token,
                Vec::new(),
            ));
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
            let mut plan = self.make_noop_plan(
                paths,
                target_id,
                ClientAction::Withdraw,
                epoch,
                expires_at,
                CommitOutcomeState::Conflict,
                false,
                to_keep_user_count,
                Vec::new(),
                conflicts,
                vec![SanitizedChange {
                    action: "withdraw".to_string(),
                    target_alias: paths.target.folder_name().to_string(),
                    relative_label: "model-connections.json".to_string(),
                    masked_diff: "基准快照损坏，冻结撤回操作".to_string(),
                }],
                snapshot_token,
                Vec::new(),
            );
            plan.confirm_conflicts = confirm_conflicts.to_vec();
            return Ok(plan);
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
            let mut plan = self.make_noop_plan(
                paths,
                target_id,
                ClientAction::Withdraw,
                epoch,
                expires_at,
                outcome,
                false,
                to_keep_user_count,
                to_remove,
                conflicts,
                changes,
                snapshot_token,
                Vec::new(),
            );
            plan.confirm_conflicts = confirm_conflicts.to_vec();
            return Ok(plan);
        }

        if next_conn_bytes.is_empty() {
            next_conn_bytes =
                render_json_with_format(&next_entries, conn_fmt).map_err(map_slots_err)?;
        }

        let mut mutations = Vec::new();
        let mut changes = Vec::new();
        push_file_mutation(
            &mut mutations,
            &mut changes,
            &paths.connections_path,
            paths.target,
            "withdraw",
            "model-connections.json",
            conn_raw,
            next_conn_bytes.clone(),
            if is_exact_h1 {
                format!("精确撤回至干净基准 H1（保留 {} 项用户配置）", to_keep_user_count)
            } else {
                format!(
                    "差量撤回 {} 项受管配置并合并保留 {} 项用户改动",
                    to_remove.len() + (conflicts.len() - preserved_conflicts.len()),
                    to_keep_user_count
                )
            },
        );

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
                            push_file_mutation(
                                &mut mutations,
                                &mut changes,
                                &paths.slots_path,
                                paths.target,
                                "withdraw",
                                "native-model-slots.json",
                                slots_raw,
                                h1_slots_bytes.clone(),
                                "恢复干净槽位基准 H1".to_string(),
                            );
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
        let mut ev_vec: Vec<String> = owner_ledger
            .map(|l| l.evidenced_short_ids.clone())
            .unwrap_or_default();
        if ev_vec.is_empty() {
            for r in &next_managed {
                ev_vec.push(derive_short_id12(&r.id).to_ascii_lowercase());
            }
        }

        let next_ledger = build_next_ledger(
            target_id,
            &self.instance_id,
            owner_ledger,
            owner_ledger.is_some_and(|l| l.legacy_repaired),
            sha256_hex(&next_conn_bytes),
            next_conn_bytes,
            owner_ledger.and_then(|l| l.h1_slots_sha256.clone()),
            owner_ledger.and_then(|l| l.h1_slots_bytes.clone()),
            next_managed,
            &mut ev_vec,
        );

        let mut plan = self.make_active_plan(
            paths,
            target_id,
            ClientAction::Withdraw,
            epoch,
            expires_at,
            changes,
            conflicts.len(),
            outcome,
            to_keep_user_count,
            snapshot_token,
            mutations,
            Some(next_ledger),
            Vec::new(),
        );
        plan.revert_to_remove = to_remove;
        plan.revert_conflicts = conflicts;
        plan.confirm_conflicts = confirm_conflicts.to_vec();
        Ok(plan)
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
                ferr(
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
            return Err(ferr(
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
            return Err(ferr(
                FusionErrorCode::StaleEpoch,
                "配置代次已变更，请重新预览",
                false,
                "re_preview",
            ));
        }

        // Recover any unfinished crash journals BEFORE acquiring total-order locks to avoid self-deadlock.
        let rec = self.recover_unfinished_transactions()?;
        if rec.conflicts > 0 {
            return Err(ferr(
                FusionErrorCode::RecoveryRequired,
                "检测到未结事务存在第三方并发修改冲突，已冻结写入",
                false,
                "review_conflict",
            ));
        }

        let file_refs: Vec<&Path> = plan.mutations.iter().map(|m| m.path.as_path()).collect();
        let _locks = acquire_total_order_locks(
            &self.locks_dir(),
            &[&plan.target_id],
            &file_refs,
            self.lock_timeout,
        )?;

        // Verify current disk bytes match pre-hash from preview (no TOCTOU drift!)
        for m in &plan.mutations {
            let actual_sha = read_file_sha256_opt(&m.path, FusionErrorCode::Unavailable, "提交前读取校验失败")?;
            if actual_sha != m.old_sha256 {
                return Err(ferr(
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
        let journal_file = tx_folder.join("journal.enc");
        let mut journal = TxJournal {
            tx_id: tx_id.clone(),
            stage: TxStage::Prepared,
            events: Vec::new(),
        };
        write_protected_json_bytes(&tx_folder.join("plan.enc"), serde_json::to_vec(&tx_plan))?;
        save_tx_journal(&journal_file, &mut journal, TxStage::Prepared, "prepared")?;

        self.maybe_trigger_fault(TestFaultPoint::AfterPrepareBeforeApply)?;

        // Phase 2: Applying
        save_tx_journal(&journal_file, &mut journal, TxStage::Applying, "applying")?;

        let mut applied_count = 0usize;
        for (idx, m) in plan.mutations.iter().enumerate() {
            if idx == 1 {
                self.maybe_trigger_fault(TestFaultPoint::MidApplyAfterFirstFile)?;
            }
            let kind_static = allowlisted_kind_static(&m.allowlisted_kind);
            if let Some(ref new_bytes) = m.new_bytes {
                if let Err(err) = atomic_replace_client_file(&m.path, kind_static, new_bytes) {
                    if let Err(rb_err) = rollback_mutations_in_place(&plan.mutations[..applied_count]) {
                        let _ = save_tx_journal(
                            &journal_file,
                            &mut journal,
                            TxStage::RecoveryRequired,
                            "apply_failed_rollback_failed",
                        );
                        return Err(ferr(
                            FusionErrorCode::RecoveryRequired,
                            &format!(
                                "配置写入失败且自动回滚失败（{}），已保留待恢复状态（{}）",
                                rb_err.message, err.message
                            ),
                            false,
                            "review_conflict",
                        ));
                    }
                    let _ = save_tx_journal(&journal_file, &mut journal, TxStage::RolledBack, "apply_failed_rolled_back");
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
                    if let Err(rb_err) = rollback_mutations_in_place(&plan.mutations) {
                        let _ = save_tx_journal(
                            &journal_file,
                            &mut journal,
                            TxStage::RecoveryRequired,
                            "verify_mismatch_rollback_failed",
                        );
                        return Err(ferr(
                            FusionErrorCode::RecoveryRequired,
                            &format!("写后哈希校验不匹配且自动回滚失败（{}），已保留待恢复状态", rb_err.message),
                            false,
                            "review_conflict",
                        ));
                    }
                    let _ = save_tx_journal(&journal_file, &mut journal, TxStage::RolledBack, "verify_mismatch_rolled_back");
                    return Err(ferr_retry(
                        FusionErrorCode::UnknownOutcome,
                        "写后哈希校验不匹配，已自动回滚原配置",
                    ));
                }
            }
        }
        save_tx_journal(&journal_file, &mut journal, TxStage::Verified, "verified")?;

        self.maybe_trigger_fault(TestFaultPoint::AfterVerifyBeforeCommit)?;

        // Phase 4: Committed
        if let Some(ref ledger) = plan.next_owner_ledger {
            self.save_owner_ledger(ledger)?;
        }
        save_tx_journal(&journal_file, &mut journal, TxStage::Committed, "committed")?;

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

#[inline(never)]
fn split_managed_entries(
    entries: &[Value],
    evidenced_short_ids: &mut HashSet<String>,
) -> (Vec<Value>, Vec<Value>) {
    let mut kept = Vec::with_capacity(entries.len());
    let mut managed = Vec::new();
    for item in entries {
        if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
            if id.starts_with("lingohub-webquota-") {
                evidenced_short_ids.insert(derive_short_id12(id).to_ascii_lowercase());
                managed.push(item.clone());
                continue;
            }
        }
        kept.push(item.clone());
    }
    (kept, managed)
}

#[inline(never)]
fn save_tx_journal(
    journal_file: &Path,
    journal: &mut TxJournal,
    stage: TxStage,
    event: &str,
) -> Result<(), FusionError> {
    journal.stage = stage;
    journal.events.push(event.to_string());
    write_protected_json_bytes(journal_file, serde_json::to_vec(journal))
}

#[inline(never)]
fn collect_prior_by_id(
    owner_ledger: Option<&OwnerLedger>,
    legacy_manifest: Option<&LegacyConnectManifest>,
) -> BTreeMap<String, Option<Value>> {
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
    prior_by_id
}

#[inline(never)]
fn clean_orphan_slots_bytes(
    entries: &[Value],
    slots_parsed_opt: Option<&(OrderedJsonObject, TextFileFormat)>,
    evidenced_short_ids: &HashSet<String>,
) -> Result<Option<(Vec<u8>, String, usize)>, FusionError> {
    let Some((slots_obj, slots_fmt)) = slots_parsed_opt else {
        return Ok(None);
    };
    let analysis = analyze_orphan_slots(entries, slots_obj, evidenced_short_ids);
    if analysis.confirmed_orphan_keys.is_empty() {
        return Ok(None);
    }
    let remove_set: HashSet<String> = analysis.confirmed_orphan_keys.iter().cloned().collect();
    let cleaned_slots = remove_slot_keys(slots_obj, &remove_set);
    let bytes = render_json_with_format(&cleaned_slots, slots_fmt).map_err(map_slots_err)?;
    let sha = sha256_hex(&bytes);
    Ok(Some((bytes, sha, analysis.confirmed_orphan_keys.len())))
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn build_next_ledger(
    target_id: &str,
    instance_id: &str,
    prev: Option<&OwnerLedger>,
    legacy_repaired: bool,
    h1_conn_sha: String,
    h1_conn_bytes: Vec<u8>,
    h1_slots_sha: Option<String>,
    h1_slots_bytes: Option<Vec<u8>>,
    managed_entries: Vec<ManagedEntrySnapshot>,
    ev_vec: &mut Vec<String>,
) -> OwnerLedger {
    ev_vec.sort();
    ev_vec.dedup();
    OwnerLedger {
        version: 1,
        target_id: target_id.to_string(),
        owner_instance_id: instance_id.to_string(),
        foreign_owner_tag: None,
        generation: prev.map(|l| l.generation + 1).unwrap_or(1),
        legacy_repaired,
        h1_connections_sha256: Some(h1_conn_sha),
        h1_connections_bytes: Some(h1_conn_bytes),
        h1_slots_sha256: h1_slots_sha,
        h1_slots_bytes,
        managed_entries,
        evidenced_short_ids: std::mem::take(ev_vec),
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn push_file_mutation(
    mutations: &mut Vec<TxFileMutation>,
    changes: &mut Vec<SanitizedChange>,
    path: &Path,
    target: ClientTargetId,
    action: &str,
    relative_label: &str,
    old_bytes: &[u8],
    new_bytes: Vec<u8>,
    masked_diff: String,
) {
    let new_sha = sha256_hex(&new_bytes);
    mutations.push(TxFileMutation {
        path: path.to_path_buf(),
        allowlisted_kind: target.allowlisted_kind().to_string(),
        before_state: BeforeFileState::Bytes(old_bytes.to_vec()),
        old_sha256: Some(sha256_hex(old_bytes)),
        new_bytes: Some(new_bytes),
        new_sha256: Some(new_sha),
    });
    changes.push(SanitizedChange {
        action: action.to_string(),
        target_alias: target.folder_name().to_string(),
        relative_label: relative_label.to_string(),
        masked_diff,
    });
}

fn rollback_mutations_in_place(mutations: &[TxFileMutation]) -> Result<(), FusionError> {
    for m in mutations.iter().rev() {
        let kind_static = allowlisted_kind_static(&m.allowlisted_kind);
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
    let mut h = crate::crypto_util::sha256_context();
    h.update(plan_id.as_bytes());
    h.update(b"\0");
    h.update(target_id.as_bytes());
    h.update(b"\0");
    h.update(action.as_str().as_bytes());
    h.update(b"\0");
    h.update(instance_id.as_bytes());
    h.update(b"\0");
    h.update(&epoch.to_le_bytes());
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
    let d = h.finish();
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

fn map_slots_err(err: SlotsError) -> FusionError {
    match err {
        SlotsError::JsoncCommentsPresent => ferr_review(
            FusionErrorCode::Drift,
            "配置文件包含 JSONC 注释，无法安全无损自动重写，请先手动审阅或清理注释",
        ),
        SlotsError::UnsupportedEncoding(msg) => ferr_review(FusionErrorCode::Drift, &msg),
        SlotsError::InvalidJson(msg) => ferr_c("模型配置文件格式无效", &msg),
    }
}

fn map_receipt_err(err: PlanReceiptError) -> FusionError {
    match err {
        PlanReceiptError::KillSwitched => ferr(
            FusionErrorCode::Denied,
            "系统处于紧急断开状态，所有待审批凭证已作废",
            false,
            "release_kill_switch",
        ),
        PlanReceiptError::MissingOrAlreadyConsumed => ferr(
            FusionErrorCode::Denied,
            "缺少有效的单次审批凭证或凭证已被消费，禁止重放",
            false,
            "request_approval",
        ),
        PlanReceiptError::PlanMismatch | PlanReceiptError::DigestMismatch => ferr_preview(
            FusionErrorCode::Drift,
            "计划摘要与审批凭证不匹配，请重新预览并审批",
        ),
        PlanReceiptError::InstanceMismatch
        | PlanReceiptError::EpochMismatch
        | PlanReceiptError::PermissionEpochStale => ferr_preview(
            FusionErrorCode::StaleEpoch,
            "权限或实例代次已变更，审批凭证已失效，请重新预览并审批",
        ),
        PlanReceiptError::Expired => ferr_preview(
            FusionErrorCode::StaleEpoch,
            "审批凭证已过期，请重新预览并审批",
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
        .and_then(|s| serde_json::from_slice::<LegacyConnectManifest>(s.as_bytes()).ok())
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

    #[test]
    fn build_approval_binding_checks_invalid_expired_and_preserves_pending_plan() {
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("state");
        let client_dir = tmp.path().join("AGY Lab");
        fs::create_dir_all(&client_dir).unwrap();
        let conn_path = client_dir.join("model-connections.json");
        fs::write(&conn_path, b"[]\n").unwrap();

        let coord = ClientTxCoordinator::new(&state_dir, "inst-bind");
        assert_eq!(
            coord.build_approval_binding("missing-plan").unwrap_err().code,
            FusionErrorCode::StaleEpoch
        );

        let paths = ClientTargetPaths::from_connections_path(ClientTargetId::Lab, &conn_path);
        let cfg = ClientAttachConfig {
            relay_base_v1: "http://127.0.0.1:18084/v1".to_string(),
            api_key: "sk-bind".to_string(),
            models: vec!["gemini-4-neon".to_string()],
        };
        let plan = coord
            .preview(&paths, ClientAction::Attach, Some(&cfg), None, None, None)
            .unwrap();
        let (req, binding, req_id) = coord.build_approval_binding(&plan.plan_id).unwrap();
        assert_eq!(req.id, req_id);
        assert_eq!(binding.plan_id, plan.plan_id);
        assert_eq!(binding.plan_digest, plan.plan_digest);

        // Must NOT pop pending plan; calling build_approval_binding or commit_with_receipt still finds it.
        let gate = ApprovalGate::new_default();
        assert_eq!(
            approve_plan_in_gate(&gate, &plan, &req_id),
            ApprovalDecision::ApprovedOnce
        );
        assert!(coord.commit_with_receipt(&gate, &plan.plan_id, &req_id).is_ok());

        // Expired plan returns StaleEpoch and removes it from pending_plans.
        let mut expired_plan = coord
            .preview(&paths, ClientAction::Withdraw, None, None, None, None)
            .unwrap();
        let exp_id = expired_plan.plan_id.clone();
        expired_plan.expires_at_unix_ms = now_unix_ms_i64() - 1_000;
        coord
            .pending_plans
            .lock()
            .unwrap()
            .insert(exp_id.clone(), expired_plan);
        let exp_err = coord.build_approval_binding(&exp_id).unwrap_err();
        assert_eq!(exp_err.code, FusionErrorCode::StaleEpoch);
        assert!(exp_err.message.contains("已过期"));
        let gone_err = coord.build_approval_binding(&exp_id).unwrap_err();
        assert_eq!(gone_err.code, FusionErrorCode::StaleEpoch);
        assert!(gone_err.message.contains("不存在"));
    }

    #[test]
    fn rollback_failure_marks_recovery_required_and_is_not_skipped_on_recover() {
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("state");
        let client_dir = tmp.path().join("AGY Lab");
        fs::create_dir_all(&client_dir).unwrap();
        let conn_path = client_dir.join("model-connections.json");
        let slots_path = client_dir.join("native-model-slots.json");
        fs::write(&conn_path, b"[]\n").unwrap();
        fs::write(&slots_path, b"{\"officialSlots\":{}}\n").unwrap();

        let coord = ClientTxCoordinator::new(&state_dir, "inst-rbrec");
        let tx_folder = coord.tx_dir().join("tx-sim-rollback-fail");
        ensure_private_dir(&tx_folder).unwrap();

        let mutations = vec![
            TxFileMutation {
                path: conn_path.clone(),
                allowlisted_kind: "antigravity_lab".to_string(),
                before_state: BeforeFileState::Bytes(b"[]\n".to_vec()),
                old_sha256: Some(sha256_hex(b"[]\n")),
                new_bytes: Some(b"[{\"id\":\"lingohub-webquota-gemini-4-neon\"}]\n".to_vec()),
                new_sha256: Some(sha256_hex(b"[{\"id\":\"lingohub-webquota-gemini-4-neon\"}]\n")),
            },
            TxFileMutation {
                path: slots_path.clone(),
                allowlisted_kind: "antigravity_lab".to_string(),
                before_state: BeforeFileState::Bytes(b"{\"officialSlots\":{}}\n".to_vec()),
                old_sha256: Some(sha256_hex(b"{\"officialSlots\":{}}\n")),
                new_bytes: Some(b"{\"officialSlots\":{\"x\":1}}\n".to_vec()),
                new_sha256: Some(sha256_hex(b"{\"officialSlots\":{\"x\":1}}\n")),
            },
        ];

        // Simulate a failed rollback that wrote TxStage::RecoveryRequired after half-write
        fs::write(&conn_path, b"[{\"id\":\"lingohub-webquota-gemini-4-neon\"}]\n").unwrap();
        let tx_plan = TxActionPlan {
            tx_id: "tx-sim-rollback-fail".to_string(),
            plan_id: "plan-rbrec".to_string(),
            target_id: "lab-dummy".to_string(),
            action: ClientAction::Attach,
            instance_id: "inst-rbrec".to_string(),
            epoch: 1,
            created_at_ms: now_unix_ms_i64(),
            mutations,
            next_owner_ledger: OwnerLedger::default(),
        };
        write_protected_json_bytes(&tx_folder.join("plan.enc"), serde_json::to_vec(&tx_plan)).unwrap();
        let mut journal = TxJournal {
            tx_id: "tx-sim-rollback-fail".to_string(),
            stage: TxStage::Applying,
            events: vec!["applying".to_string()],
        };
        save_tx_journal(
            &tx_folder.join("journal.enc"),
            &mut journal,
            TxStage::RecoveryRequired,
            "apply_failed_rollback_failed",
        )
        .unwrap();

        // Health inspection must surface drift/conflict for RecoveryRequired
        let (drift, _) = coord.inspect_health_flags();
        assert!(drift, "RecoveryRequired journal must be detected by inspect_health_flags");

        // Make conn_path unwritable/a directory temporarily -> recovery rollback fails and stays RecoveryRequired
        fs::remove_file(&conn_path).unwrap();
        fs::create_dir_all(&conn_path).unwrap();
        let err = coord.recover_unfinished_transactions().unwrap_err();
        assert_eq!(err.code, FusionErrorCode::RecoveryRequired);
        let j_plain = read_protected_bytes(
            &tx_folder.join("journal.enc"),
            FusionErrorCode::RecoveryRequired,
            "read",
        )
        .unwrap();
        let j_after: TxJournal = serde_json::from_slice(&j_plain).unwrap();
        assert_eq!(j_after.stage, TxStage::RecoveryRequired);

        // Once obstacle cleared, recover_unfinished_transactions MUST NOT skip RecoveryRequired and rolls back cleanly!
        fs::remove_dir(&conn_path).unwrap();
        fs::write(&conn_path, b"[{\"id\":\"lingohub-webquota-gemini-4-neon\"}]\n").unwrap();
        let rep = coord.recover_unfinished_transactions().unwrap();
        assert_eq!(rep.rolled_back, 1);
        assert_eq!(fs::read(&conn_path).unwrap(), b"[]\n");
    }
}
