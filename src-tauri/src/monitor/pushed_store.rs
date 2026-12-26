//! 桌面端网页推送套餐权威存储（v2 包装格式 + 独立撤销墓碑表 + 6 态磁盘识别 + 可注入串行提交器）。
//!
//! 设计约束：
//! - `pushed_plans.json`（v2）为网页桥推送卡片与撤销墓碑的唯一权威源；`monitor_cache.json` 仅为派生展示缓存，
//!   绝不从 `monitor_cache.json` 隐式迁移或复活未授权/已删除卡片。
//! - 区分磁盘加载态：`NotCreated` / `ValidEmpty` / `LoadedV2` / `LegacyV1` /
//!   `UnknownFutureVersion(u32)`（只读隔离绝不覆写） / `Corrupted(String)`（保留原文件并标记告警） / `IoError(String)`。
//! - 串行提交器先构造候选并完成原子写盘（传播 `Result`，绝不吞错），写盘成功后再推进内存版本与状态；
//!   写盘失败不推进版本、不改内存权威状态。
//! - 活动卡片上限为 32 条（满表仅淘汰最旧的活动网页绑定），独立 `revocations` 墓碑表不参与 32 条普通卡片淘汰。

use crate::config::{atomic_write_bytes, is_valid_plan_provider_id};
use crate::infra::time::now_unix_ms;
use crate::monitor::{sanitize_console_url, LimitProviderStatus};
use crate::AppError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const PUSHED_STORE_VERSION: u32 = 2;
pub const MAX_PUSHED_PLANS: usize = 32;
pub const MAX_ACKED_REVOCATIONS_HISTORY: usize = 256;

/// 底层原始读取结果（区分文件尚未创建 vs 读取到的原始字节）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawStoreRead {
    NotFound,
    Bytes(Vec<u8>),
}

/// 可注入持久化 I/O 接口：支持真实原子落盘、内存测试引擎显式无路径模式及单测故障注入。
pub trait PushedStoreIo: Send + Sync {
    fn is_persistent(&self) -> bool {
        true
    }

    fn read_raw(&self) -> Result<RawStoreRead, AppError>;

    fn write_atomic(&self, bytes: &[u8]) -> Result<(), AppError>;
}

/// 内存测试引擎显式无路径模式（绝不触碰磁盘）。
#[derive(Debug, Default)]
pub struct InMemoryPushedStoreIo;

impl PushedStoreIo for InMemoryPushedStoreIo {
    fn is_persistent(&self) -> bool {
        false
    }

    fn read_raw(&self) -> Result<RawStoreRead, AppError> {
        Ok(RawStoreRead::NotFound)
    }

    fn write_atomic(&self, _bytes: &[u8]) -> Result<(), AppError> {
        Ok(())
    }
}

/// 真实磁盘原子持久化实现。
#[derive(Debug, Clone)]
pub struct DiskPushedStoreIo {
    path: PathBuf,
}

impl DiskPushedStoreIo {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl PushedStoreIo for DiskPushedStoreIo {
    fn read_raw(&self) -> Result<RawStoreRead, AppError> {
        match fs::read(&self.path) {
            Ok(bytes) => Ok(RawStoreRead::Bytes(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(RawStoreRead::NotFound),
            Err(e) => Err(AppError::Io(format!(
                "读取网页套餐权威存储失败 ({}): {}",
                self.path.file_name().and_then(|n| n.to_str()).unwrap_or("pushed_plans.json"),
                e
            ))),
        }
    }

    fn write_atomic(&self, bytes: &[u8]) -> Result<(), AppError> {
        atomic_write_bytes(&self.path, bytes)
    }
}

/// 闭包适配器：便于单元测试注入受控读盘/写盘故障。
pub struct FnPushedStoreIo<R, W>
where
    R: Fn() -> Result<RawStoreRead, AppError> + Send + Sync,
    W: Fn(&[u8]) -> Result<(), AppError> + Send + Sync,
{
    read_fn: R,
    write_fn: W,
}

impl<R, W> FnPushedStoreIo<R, W>
where
    R: Fn() -> Result<RawStoreRead, AppError> + Send + Sync,
    W: Fn(&[u8]) -> Result<(), AppError> + Send + Sync,
{
    pub fn new(read_fn: R, write_fn: W) -> Self {
        Self { read_fn, write_fn }
    }
}

impl<R, W> PushedStoreIo for FnPushedStoreIo<R, W>
where
    R: Fn() -> Result<RawStoreRead, AppError> + Send + Sync,
    W: Fn(&[u8]) -> Result<(), AppError> + Send + Sync,
{
    fn read_raw(&self) -> Result<RawStoreRead, AppError> {
        (self.read_fn)()
    }

    fn write_atomic(&self, bytes: &[u8]) -> Result<(), AppError> {
        (self.write_fn)(bytes)
    }
}

/// 磁盘加载态分类（严格区分 6 种边界态 + 正常非空 v2 态）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushedStoreLoadState {
    /// 文件尚未创建（首次启动或显式无路径内存模式）
    NotCreated,
    /// 合法 v2 空表（`items` 与 `revocations` 均为空）
    ValidEmpty,
    /// 合法 v2 非空记录
    LoadedV2,
    /// 已知旧版 v1 包装格式或早期裸数组（兼容读取，下次提交时升级写为 v2）
    LegacyV1,
    /// 未知高版本格式（`version > 2`，只读隔离，绝不覆写原文件）
    UnknownFutureVersion(u32),
    /// 结构损坏或缺失必要字段（保留原文件，停止隐式旧缓存迁移并标记损坏告警）
    Corrupted(String),
    /// 权限不足或底层读取 I/O 错误（停止隐式旧缓存迁移，不盲目覆写）
    IoError(String),
}

impl PushedStoreLoadState {
    pub fn is_writable(&self) -> bool {
        matches!(
            self,
            Self::NotCreated | Self::ValidEmpty | Self::LoadedV2 | Self::LegacyV1
        )
    }

    pub fn warning_message(&self) -> Option<String> {
        match self {
            Self::NotCreated | Self::ValidEmpty | Self::LoadedV2 | Self::LegacyV1 => None,
            Self::UnknownFutureVersion(ver) => Some(format!(
                "检测到更高版本的网页套餐存储格式 (v{})，已进入只读隔离保护模式（原文件未覆盖），请升级智枢桌面端",
                ver
            )),
            Self::Corrupted(reason) => Some(format!(
                "网页套餐存储文件 pushed_plans.json 已损坏（{}），已保留原文件并暂停自动恢复，请检查或清理后重新绑定",
                reason
            )),
            Self::IoError(reason) => Some(format!(
                "网页套餐存储文件读取失败（{}），已暂停写入以保护既有数据",
                reason
            )),
        }
    }
}

/// 活动网页桥绑定记录（v2 `items` 元素）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushedPlanBinding {
    pub binding_id: String,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_host: Option<String>,
    #[serde(default)]
    pub is_legacy_v1: bool,
    pub status: LimitProviderStatus,
}

/// 独立撤销墓碑记录（v2 `revocations` 元素，不参与 32 条普通卡片淘汰）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRevocationRecord {
    pub revocation_version: u64,
    pub binding_id: String,
    pub provider_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_host: Option<String>,
    pub revoked_at_ms: u64,
    #[serde(default)]
    pub acked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acked_at_ms: Option<u64>,
    #[serde(default)]
    pub extension_stopped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_state: Option<String>,
    /// 当用户后续通过 `explicit_bind: true` 同源重新绑定新 `binding_id` 时置为 `true`：
    /// 旧 `binding_id` 依然被墓碑永久拦截且可正常接收旧回执，但不再通过 `dashboard.get` 按同源广播误伤新绑定。
    #[serde(default)]
    pub superseded: bool,
}

/// `dashboard.get` 下发给扩展对账的待确认撤销通知。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRevocationNotice {
    pub binding_id: String,
    pub provider_id: String,
    pub origin: Option<String>,
    pub revocation_version: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedPushedPlansV2 {
    version: u32,
    items: Vec<PushedPlanBinding>,
    revocations: Vec<PlanRevocationRecord>,
}

/// `plan_sync.push` 入参模型。
#[derive(Debug, Clone)]
pub struct PlanPushRequest {
    pub status: LimitProviderStatus,
    pub binding_id: Option<String>,
    pub seq: Option<u64>,
    pub explicit_bind: bool,
    pub origin: Option<String>,
    pub source_host: Option<String>,
}

/// `plan_sync.push` 提交成功返回结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanPushOutcome {
    pub binding_id: String,
    pub provider_id: String,
    pub seq: u64,
    pub updated_at_ms: u64,
    pub evicted_provider_ids: Vec<String>,
    pub commit_version: u64,
}

/// `plan_sync.push` 结构化拒绝原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushPlanError {
    BindingRevoked {
        revocation_version: u64,
        binding_id: Option<String>,
        provider_id: String,
        origin: Option<String>,
        message: String,
    },
    UpgradeRequired {
        message: String,
    },
    StaleSequence {
        current_seq: u64,
        incoming_seq: u64,
        message: String,
    },
    InvalidRequest(String),
    Storage(String),
}

impl PushPlanError {
    pub fn message(&self) -> &str {
        match self {
            Self::BindingRevoked { message, .. }
            | Self::UpgradeRequired { message }
            | Self::StaleSequence { message, .. }
            | Self::InvalidRequest(message)
            | Self::Storage(message) => message,
        }
    }
}

/// 桌面撤销绑定提交结果。
#[derive(Debug, Clone)]
pub struct PlanRevokeOutcome {
    pub removed_binding: Option<PushedPlanBinding>,
    pub revocation: PlanRevocationRecord,
    pub commit_version: u64,
}

/// `plan_sync.ack_revoke` 入参模型。
#[derive(Debug, Clone)]
pub struct PlanRevokeAckRequest {
    pub binding_id: Option<String>,
    pub provider_id: Option<String>,
    pub origin: Option<String>,
    pub revocation_version: u64,
    pub stopped: bool,
    pub permission_state: Option<String>,
}

/// `plan_sync.ack_revoke` 提交结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRevokeAckOutcome {
    pub matched: bool,
    pub acked: bool,
    pub revocation_version: u64,
    pub stopped: bool,
    pub permission_state: String,
    pub commit_version: u64,
}

pub fn is_valid_binding_id(raw: &str) -> bool {
    let s = raw.trim();
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub fn normalize_host_str(raw: &str) -> Option<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return None;
    }
    if trimmed.contains("://") {
        let parsed = reqwest::Url::parse(&trimmed).ok()?;
        let h = parsed
            .host_str()?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        return (!h.is_empty()).then_some(h);
    }
    let no_path = trimmed.split('/').next().unwrap_or("");
    let host = no_path
        .split(':')
        .next()
        .unwrap_or("")
        .trim_end_matches('.');
    if host.is_empty()
        || host
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '?' | '#' | '@'))
    {
        return None;
    }
    Some(host.to_string())
}

fn canonical_url_origin(url: &reqwest::Url) -> Option<String> {
    let scheme = url.scheme();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let host_raw = url.host_str()?;
    let host_clean = host_raw
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host_clean.is_empty() {
        return None;
    }
    if scheme == "http" && host_clean != "127.0.0.1" && host_clean != "localhost" {
        return None;
    }
    let host_fmt = if host_clean.contains(':') {
        format!("[{}]", host_clean)
    } else {
        host_clean
    };
    match url.port() {
        Some(port) => Some(format!("{}://{}:{}", scheme, host_fmt, port)),
        None => Some(format!("{}://{}", scheme, host_fmt)),
    }
}

/// 规范化站点 Origin（仅允许 `https://host[:port]` 或本机回环 `http://127.0.0.1|localhost[:port]`）。
pub fn normalize_plan_origin(
    explicit_origin: Option<&str>,
    console_url: Option<&str>,
    source_host: Option<&str>,
) -> Option<String> {
    if let Some(raw_orig) = explicit_origin.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(parsed) = reqwest::Url::parse(raw_orig) {
            if let Some(orig) = canonical_url_origin(&parsed) {
                return Some(orig);
            }
        }
    }
    if let Some(raw_console) = console_url.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(parsed) = reqwest::Url::parse(raw_console) {
            if let Some(orig) = canonical_url_origin(&parsed) {
                return Some(orig);
            }
        }
    }
    if let Some(host) = source_host.and_then(normalize_host_str) {
        if host != "127.0.0.1" && host != "localhost" {
            return Some(format!("https://{}", host));
        }
    }
    None
}

pub fn sanitize_pushed_plan_entry(mut lim: LimitProviderStatus) -> Option<LimitProviderStatus> {
    let norm_id = lim.id.trim().to_ascii_lowercase();
    if !is_valid_plan_provider_id(&norm_id) {
        return None;
    }
    if lim.credential_source != "browser_push" || lim.status != "ok" {
        return None;
    }
    lim.id = norm_id;
    lim.console_url = lim.console_url.take().and_then(|u| sanitize_console_url(&u));
    lim.cred_fingerprint = None;
    Some(lim)
}

pub fn sanitize_permission_state(raw: Option<&str>) -> String {
    let cleaned: String = raw
        .unwrap_or("unknown")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "unknown".to_string()
    } else {
        trimmed.chars().take(32).collect()
    }
}

#[derive(Debug, Clone)]
struct PushedStoreInner {
    load_state: PushedStoreLoadState,
    commit_version: u64,
    next_revocation_version: u64,
    next_binding_nonce: u64,
    /// Keyed by normalized `provider_id` (`status.id`).
    items: HashMap<String, PushedPlanBinding>,
    /// Independent revocation tombstones (never evicted by the 32-item ordinary card cap).
    revocations: Vec<PlanRevocationRecord>,
}

impl PushedStoreInner {
    fn empty(load_state: PushedStoreLoadState) -> Self {
        Self {
            load_state,
            commit_version: 0,
            next_revocation_version: 1,
            next_binding_nonce: 1,
            items: HashMap::new(),
            revocations: Vec::new(),
        }
    }

    fn mint_binding_id(&mut self, now_ms: u64) -> String {
        for _ in 0..1024 {
            let nonce = self.next_binding_nonce;
            self.next_binding_nonce = self.next_binding_nonce.saturating_add(1);
            let candidate = format!("bind-{:x}-{:x}", now_ms, nonce);
            let used_active = self.items.values().any(|b| b.binding_id == candidate);
            let used_revoked = self.revocations.iter().any(|r| r.binding_id == candidate);
            if !used_active && !used_revoked {
                return candidate;
            }
        }
        format!("bind-{}", uuid::Uuid::new_v4().simple())
    }

    fn alloc_revocation_version(&mut self) -> u64 {
        let max_existing = self
            .revocations
            .iter()
            .map(|r| r.revocation_version)
            .max()
            .unwrap_or(0);
        let next = self.next_revocation_version.max(max_existing.saturating_add(1));
        self.next_revocation_version = next.saturating_add(1);
        next
    }

    fn to_persisted_v2(&self) -> PersistedPushedPlansV2 {
        let mut items: Vec<PushedPlanBinding> = self
            .items
            .values()
            .cloned()
            .map(|mut b| {
                b.status.cred_fingerprint = None;
                b.status.console_url = b
                    .status
                    .console_url
                    .take()
                    .and_then(|u| sanitize_console_url(&u));
                b
            })
            .collect();
        items.sort_by(|a, b| a.status.id.cmp(&b.status.id));

        let mut revocations = self.revocations.clone();
        revocations.sort_by_key(|r| r.revocation_version);

        PersistedPushedPlansV2 {
            version: PUSHED_STORE_VERSION,
            items,
            revocations,
        }
    }
}

fn parse_v1_items(arr: &[Value]) -> Result<HashMap<String, PushedPlanBinding>, String> {
    let mut parsed_list: Vec<LimitProviderStatus> = Vec::with_capacity(arr.len());
    for (idx, item_val) in arr.iter().enumerate() {
        if !item_val.is_object() {
            return Err(format!("v1 items[{}] 不是 JSON 对象", idx));
        }
        let lim: LimitProviderStatus = serde_json::from_value(item_val.clone())
            .map_err(|e| format!("v1 items[{}] 字段格式损坏: {}", idx, e))?;
        let clean = sanitize_pushed_plan_entry(lim)
            .ok_or_else(|| format!("v1 items[{}] 套餐 ID 或来源非法", idx))?;
        parsed_list.push(clean);
    }

    parsed_list.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut map = HashMap::new();
    for clean in parsed_list {
        if map.contains_key(&clean.id) {
            continue;
        }
        if map.len() >= MAX_PUSHED_PLANS {
            break;
        }
        let origin = normalize_plan_origin(None, clean.console_url.as_deref(), None);
        let host = origin.as_deref().and_then(normalize_host_str);
        let binding_id = format!("legacy-v1-{}", clean.id);
        map.insert(
            clean.id.clone(),
            PushedPlanBinding {
                binding_id,
                seq: 1,
                source_origin: origin,
                source_host: host,
                is_legacy_v1: true,
                status: clean,
            },
        );
    }
    Ok(map)
}

fn parse_v2_store(
    items_arr: &[Value],
    rev_arr: &[Value],
) -> Result<(HashMap<String, PushedPlanBinding>, Vec<PlanRevocationRecord>), String> {
    let mut raw_bindings: Vec<PushedPlanBinding> = Vec::with_capacity(items_arr.len());
    for (idx, val) in items_arr.iter().enumerate() {
        let Some(obj) = val.as_object() else {
            return Err(format!("v2 items[{}] 不是 JSON 对象", idx));
        };
        let Some(bid) = obj.get("binding_id").and_then(Value::as_str) else {
            return Err(format!("v2 items[{}] 缺少字符串型 binding_id", idx));
        };
        if !is_valid_binding_id(bid) {
            return Err(format!("v2 items[{}] binding_id 格式无效", idx));
        }
        if !obj.get("status").is_some_and(Value::is_object) {
            return Err(format!("v2 items[{}] 缺少有效的 status 对象", idx));
        }
        let mut binding: PushedPlanBinding = serde_json::from_value(val.clone())
            .map_err(|e| format!("v2 items[{}] 反序列化失败: {}", idx, e))?;
        binding.binding_id = bid.trim().to_string();
        binding.status = sanitize_pushed_plan_entry(binding.status)
            .ok_or_else(|| format!("v2 items[{}] status 未通过安全校验", idx))?;
        binding.source_origin = normalize_plan_origin(
            binding.source_origin.as_deref(),
            binding.status.console_url.as_deref(),
            binding.source_host.as_deref(),
        );
        binding.source_host = binding
            .source_host
            .as_deref()
            .and_then(normalize_host_str)
            .or_else(|| binding.source_origin.as_deref().and_then(normalize_host_str));
        raw_bindings.push(binding);
    }

    raw_bindings.sort_by(|a, b| {
        b.status
            .updated_at_ms
            .cmp(&a.status.updated_at_ms)
            .then_with(|| a.status.id.cmp(&b.status.id))
    });

    let mut items_map = HashMap::new();
    let mut seen_binding_ids = std::collections::HashSet::new();
    for b in raw_bindings {
        if items_map.contains_key(&b.status.id) || !seen_binding_ids.insert(b.binding_id.clone()) {
            continue;
        }
        if items_map.len() >= MAX_PUSHED_PLANS {
            break;
        }
        items_map.insert(b.status.id.clone(), b);
    }

    let mut revocations: Vec<PlanRevocationRecord> = Vec::with_capacity(rev_arr.len());
    let mut seen_rev_versions = std::collections::HashSet::new();
    for (idx, val) in rev_arr.iter().enumerate() {
        let Some(obj) = val.as_object() else {
            return Err(format!("v2 revocations[{}] 不是 JSON 对象", idx));
        };
        let Some(ver) = obj.get("revocation_version").and_then(Value::as_u64) else {
            return Err(format!("v2 revocations[{}] 缺少有效的 revocation_version", idx));
        };
        if ver == 0 || !seen_rev_versions.insert(ver) {
            return Err(format!("v2 revocations[{}] revocation_version 非法或重复", idx));
        }
        let mut rec: PlanRevocationRecord = serde_json::from_value(val.clone())
            .map_err(|e| format!("v2 revocations[{}] 反序列化失败: {}", idx, e))?;
        rec.binding_id = rec.binding_id.trim().to_string();
        rec.provider_id = rec.provider_id.trim().to_ascii_lowercase();
        if !is_valid_binding_id(&rec.binding_id) || !is_valid_plan_provider_id(&rec.provider_id) {
            return Err(format!("v2 revocations[{}] 绑定或套餐 ID 非法", idx));
        }
        rec.origin = normalize_plan_origin(rec.origin.as_deref(), None, rec.source_host.as_deref());
        rec.source_host = rec
            .source_host
            .as_deref()
            .and_then(normalize_host_str)
            .or_else(|| rec.origin.as_deref().and_then(normalize_host_str));
        revocations.push(rec);
    }
    revocations.sort_by_key(|r| r.revocation_version);

    Ok((items_map, revocations))
}

fn load_inner_from_io(io: &dyn PushedStoreIo) -> PushedStoreInner {
    let raw_bytes = match io.read_raw() {
        Ok(RawStoreRead::NotFound) => return PushedStoreInner::empty(PushedStoreLoadState::NotCreated),
        Ok(RawStoreRead::Bytes(bytes)) => bytes,
        Err(err) => return PushedStoreInner::empty(PushedStoreLoadState::IoError(err.to_string())),
    };

    let root: Value = match serde_json::from_slice(&raw_bytes) {
        Ok(v) => v,
        Err(e) => {
            return PushedStoreInner::empty(PushedStoreLoadState::Corrupted(format!(
                "JSON 语法错误: {}",
                e
            )));
        }
    };

    match root {
        Value::Array(arr) => match parse_v1_items(&arr) {
            Ok(items) => PushedStoreInner {
                load_state: PushedStoreLoadState::LegacyV1,
                commit_version: 0,
                next_revocation_version: 1,
                next_binding_nonce: 1,
                items,
                revocations: Vec::new(),
            },
            Err(reason) => PushedStoreInner::empty(PushedStoreLoadState::Corrupted(reason)),
        },
        Value::Object(map) => {
            let Some(ver_val) = map.get("version") else {
                return PushedStoreInner::empty(PushedStoreLoadState::Corrupted(
                    "缺少必需的 version 字段".into(),
                ));
            };
            let Some(ver_u64) = ver_val.as_u64() else {
                return PushedStoreInner::empty(PushedStoreLoadState::Corrupted(
                    "version 字段必须为正整数".into(),
                ));
            };
            if ver_u64 == 0 {
                return PushedStoreInner::empty(PushedStoreLoadState::Corrupted(
                    "version 不能为 0".into(),
                ));
            }
            if ver_u64 > PUSHED_STORE_VERSION as u64 {
                let clamped = ver_u64.min(u32::MAX as u64) as u32;
                return PushedStoreInner::empty(PushedStoreLoadState::UnknownFutureVersion(clamped));
            }

            let ver = ver_u64 as u32;
            if ver == 1 {
                let Some(items_arr) = map.get("items").and_then(Value::as_array) else {
                    return PushedStoreInner::empty(PushedStoreLoadState::Corrupted(
                        "v1 格式缺少有效的 items 数组".into(),
                    ));
                };
                match parse_v1_items(items_arr) {
                    Ok(items) => PushedStoreInner {
                        load_state: PushedStoreLoadState::LegacyV1,
                        commit_version: 0,
                        next_revocation_version: 1,
                        next_binding_nonce: 1,
                        items,
                        revocations: Vec::new(),
                    },
                    Err(reason) => PushedStoreInner::empty(PushedStoreLoadState::Corrupted(reason)),
                }
            } else {
                let Some(items_arr) = map.get("items").and_then(Value::as_array) else {
                    return PushedStoreInner::empty(PushedStoreLoadState::Corrupted(
                        "v2 格式缺少有效的 items 数组".into(),
                    ));
                };
                let Some(rev_arr) = map.get("revocations").and_then(Value::as_array) else {
                    return PushedStoreInner::empty(PushedStoreLoadState::Corrupted(
                        "v2 格式缺少有效的 revocations 数组".into(),
                    ));
                };
                match parse_v2_store(items_arr, rev_arr) {
                    Ok((items, revocations)) => {
                        let max_rev = revocations
                            .iter()
                            .map(|r| r.revocation_version)
                            .max()
                            .unwrap_or(0);
                        let load_state = if items.is_empty() && revocations.is_empty() {
                            PushedStoreLoadState::ValidEmpty
                        } else {
                            PushedStoreLoadState::LoadedV2
                        };
                        PushedStoreInner {
                            load_state,
                            commit_version: 0,
                            next_revocation_version: max_rev.saturating_add(1),
                            next_binding_nonce: (items.len() + revocations.len() + 1) as u64,
                            items,
                            revocations,
                        }
                    }
                    Err(reason) => PushedStoreInner::empty(PushedStoreLoadState::Corrupted(reason)),
                }
            }
        }
        _ => PushedStoreInner::empty(PushedStoreLoadState::Corrupted(
            "根节点必须为 JSON 对象或数组".into(),
        )),
    }
}

fn tombstone_matches_source(
    rec: &PlanRevocationRecord,
    provider_id: &str,
    origin: Option<&str>,
    source_host: Option<&str>,
) -> bool {
    if rec.superseded {
        return false;
    }
    if rec.provider_id == provider_id {
        return true;
    }
    if let (Some(ro), Some(io)) = (rec.origin.as_deref(), origin) {
        if ro.eq_ignore_ascii_case(io) {
            return true;
        }
    }
    if rec.origin.is_none() && origin.is_none() {
        if let (Some(rh), Some(ih)) = (rec.source_host.as_deref(), source_host) {
            if rh.eq_ignore_ascii_case(ih) {
                return true;
            }
        }
    }
    false
}

/// 网页推送套餐与撤销墓碑的桌面权威串行提交器。
pub struct PushedPlanStore {
    io: Arc<dyn PushedStoreIo>,
    inner: Mutex<PushedStoreInner>,
}

impl PushedPlanStore {
    pub fn new_in_memory() -> Self {
        Self::with_io(Arc::new(InMemoryPushedStoreIo))
    }

    pub fn open_disk(path: PathBuf) -> Self {
        Self::with_io(Arc::new(DiskPushedStoreIo::new(path)))
    }

    pub fn with_io(io: Arc<dyn PushedStoreIo>) -> Self {
        let loaded = load_inner_from_io(io.as_ref());
        Self {
            io,
            inner: Mutex::new(loaded),
        }
    }

    pub fn is_persistent(&self) -> bool {
        self.io.is_persistent()
    }

    pub fn load_state(&self) -> PushedStoreLoadState {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .load_state
            .clone()
    }

    pub fn store_warning(&self) -> Option<String> {
        self.load_state().warning_message()
    }

    pub fn commit_version(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .commit_version
    }

    pub fn has_active_provider(&self, provider_id: &str) -> bool {
        let norm = provider_id.trim().to_ascii_lowercase();
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .items
            .contains_key(&norm)
    }

    pub fn has_active_binding(&self, provider_id: &str, binding_id: Option<&str>) -> bool {
        let norm = provider_id.trim().to_ascii_lowercase();
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let Some(b) = guard.items.get(&norm) else {
            return false;
        };
        match binding_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(bid) => b.binding_id == bid,
            None => true,
        }
    }

    /// 返回当前活动绑定的 `LimitProviderStatus` 投影列表（`cred_fingerprint` 始终保持 `None`）。
    pub fn list_active_limits(&self) -> Vec<LimitProviderStatus> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut items: Vec<LimitProviderStatus> = guard
            .items
            .values()
            .map(|b| {
                let mut st = b.status.clone();
                st.cred_fingerprint = None;
                st
            })
            .collect();
        items.sort_by(|a, b| a.id.cmp(&b.id));
        items
    }

    pub fn list_active_bindings(&self) -> Vec<PushedPlanBinding> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut list: Vec<PushedPlanBinding> = guard.items.values().cloned().collect();
        list.sort_by(|a, b| a.status.id.cmp(&b.status.id));
        list
    }

    pub fn list_all_revocations(&self) -> Vec<PlanRevocationRecord> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut list = guard.revocations.clone();
        list.sort_by_key(|r| r.revocation_version);
        list
    }

    /// 返回尚未确认停采且未被显式重绑取代的撤销墓碑通知（供 `dashboard.get` 下发）。
    pub fn list_pending_revocation_notices(&self) -> Vec<PlanRevocationNotice> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut notices: Vec<PlanRevocationNotice> = guard
            .revocations
            .iter()
            .filter(|r| !r.acked && !r.superseded)
            .map(|r| PlanRevocationNotice {
                binding_id: r.binding_id.clone(),
                provider_id: r.provider_id.clone(),
                origin: r.origin.clone(),
                revocation_version: r.revocation_version,
            })
            .collect();
        notices.sort_by_key(|n| n.revocation_version);
        notices
    }

    fn persist_candidate_locked(&self, candidate: &mut PushedStoreInner) -> Result<(), AppError> {
        if !candidate.load_state.is_writable() {
            let reason = candidate
                .load_state
                .warning_message()
                .unwrap_or_else(|| "网页套餐存储处于只读保护状态".into());
            return Err(AppError::State(reason));
        }
        let disk = candidate.to_persisted_v2();
        let bytes = serde_json::to_vec(&disk)?;
        self.io.write_atomic(&bytes)?;
        candidate.load_state = if candidate.items.is_empty() && candidate.revocations.is_empty() {
            PushedStoreLoadState::ValidEmpty
        } else {
            PushedStoreLoadState::LoadedV2
        };
        Ok(())
    }

    /// 串行校验并提交 `plan_sync.push`（含 R3 撤销墓碑拦截、显式重绑签发新 `binding_id`、单调序号与 32 条淘汰）。
    pub fn apply_push(&self, mut req: PlanPushRequest) -> Result<PlanPushOutcome, PushPlanError> {
        let norm_id = req.status.id.trim().to_ascii_lowercase();
        if !is_valid_plan_provider_id(&norm_id) {
            return Err(PushPlanError::InvalidRequest(
                "仅允许 webplan- 或 plan- 前缀的合法套餐 ID（限 48 字符内小写字母/数字/-/_）"
                    .into(),
            ));
        }
        if let Some(ref bid) = req.binding_id {
            if !is_valid_binding_id(bid) {
                return Err(PushPlanError::InvalidRequest(
                    "binding_id 格式无效（限 1-96 字符 ASCII 字母/数字/-/./_/:）".into(),
                ));
            }
        }

        req.status.id = norm_id.clone();
        req.status.credential_source = "browser_push".to_string();
        req.status.status = "ok".to_string();
        req.status.has_credential = true;
        req.status.console_url = req
            .status
            .console_url
            .take()
            .and_then(|u| sanitize_console_url(&u));
        req.status.cred_fingerprint = None;
        let now_ms = now_unix_ms();
        if req.status.updated_at_ms == 0 {
            req.status.updated_at_ms = now_ms;
        }
        let updated_at_ms = req.status.updated_at_ms;

        let clean_host = req
            .source_host
            .as_deref()
            .and_then(normalize_host_str)
            .or_else(|| {
                req.status
                    .console_url
                    .as_deref()
                    .and_then(normalize_host_str)
            });
        let clean_origin = normalize_plan_origin(
            req.origin.as_deref(),
            req.status.console_url.as_deref(),
            clean_host.as_deref(),
        );
        let req_bid = req
            .binding_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if !guard.load_state.is_writable() {
            return Err(PushPlanError::Storage(
                guard
                    .load_state
                    .warning_message()
                    .unwrap_or_else(|| "网页套餐存储不可写".into()),
            ));
        }

        let mut candidate = guard.clone();
        let mut evicted_provider_ids: Vec<String> = Vec::new();

        let (final_binding_id, final_seq) = if req.explicit_bind {
            // 显式绑定/换绑：若客户端未提供或提供的是曾被使用/已撤销的旧 ID，一律由桌面签发全新 binding_id
            let chosen_bid = match req_bid {
                Some(ref client_bid)
                    if !candidate.items.values().any(|b| b.binding_id == *client_bid)
                        && !candidate.revocations.iter().any(|r| r.binding_id == *client_bid) =>
                {
                    client_bid.clone()
                }
                _ => candidate.mint_binding_id(now_ms),
            };
            let seq = req.seq.unwrap_or(1).max(1);

            // v2.4 单配置档同源单活动绑定：显式重绑同源站点时，清理同源旧 provider 条目
            if let Some(ref orig) = clean_origin {
                let stale_same_origin_keys: Vec<String> = candidate
                    .items
                    .iter()
                    .filter(|(k, v)| {
                        *k != &norm_id
                            && v.source_origin
                                .as_deref()
                                .is_some_and(|so| so.eq_ignore_ascii_case(orig))
                    })
                    .map(|(k, _)| k.clone())
                    .collect();
                for k in stale_same_origin_keys {
                    candidate.items.remove(&k);
                    evicted_provider_ids.push(k);
                }
            }

            // 将同源/同 provider 的旧墓碑标记为 superseded（保留旧 binding_id 墓碑用于拒收旧票据与幂等回执，避免误杀新绑定）
            for rev in &mut candidate.revocations {
                if tombstone_matches_source(
                    rev,
                    &norm_id,
                    clean_origin.as_deref(),
                    clean_host.as_deref(),
                ) {
                    rev.superseded = true;
                }
            }

            // 32 条普通活动卡片满表淘汰（绝不淘汰 revocations 墓碑表）
            if !candidate.items.contains_key(&norm_id) && candidate.items.len() >= MAX_PUSHED_PLANS {
                if let Some(oldest_key) = candidate
                    .items
                    .iter()
                    .min_by(|(ka, va), (kb, vb)| {
                        va.status
                            .updated_at_ms
                            .cmp(&vb.status.updated_at_ms)
                            .then_with(|| ka.cmp(kb))
                    })
                    .map(|(k, _)| k.clone())
                {
                    candidate.items.remove(&oldest_key);
                    evicted_provider_ids.push(oldest_key);
                }
            }

            candidate.items.insert(
                norm_id.clone(),
                PushedPlanBinding {
                    binding_id: chosen_bid.clone(),
                    seq,
                    source_origin: clean_origin,
                    source_host: clean_host,
                    is_legacy_v1: false,
                    status: req.status,
                },
            );
            (chosen_bid, seq)
        } else if let Some(ref bid) = req_bid {
            // v2 普通推送（带 binding_id，非 explicit_bind）：
            // 1) 命中撤销墓碑立即返回 binding_revoked 含 revocation_version
            if let Some(rev) = candidate
                .revocations
                .iter()
                .rev()
                .find(|r| r.binding_id == *bid)
            {
                return Err(PushPlanError::BindingRevoked {
                    revocation_version: rev.revocation_version,
                    binding_id: Some(bid.clone()),
                    provider_id: norm_id,
                    origin: rev.origin.clone().or(clean_origin),
                    message: "该网页套餐绑定已在智枢桌面端停止同步并撤销".into(),
                });
            }

            // 2) 普通推送仅允许更新现存有效绑定，禁止暗中新建或跨站换绑
            let Some(existing) = candidate.items.get_mut(&norm_id) else {
                if let Some(rev) = candidate.revocations.iter().rev().find(|r| {
                    tombstone_matches_source(
                        r,
                        &norm_id,
                        clean_origin.as_deref(),
                        clean_host.as_deref(),
                    )
                }) {
                    return Err(PushPlanError::BindingRevoked {
                        revocation_version: rev.revocation_version,
                        binding_id: Some(bid.clone()),
                        provider_id: norm_id,
                        origin: rev.origin.clone().or(clean_origin),
                        message: "该网页套餐来源已在智枢桌面端停止同步并撤销".into(),
                    });
                }
                return Err(PushPlanError::InvalidRequest(
                    "未找到对应的活动绑定记录，普通推送不可直接创建授权，请在扩展中点击「自动同步此站」显式绑定"
                        .into(),
                ));
            };

            if existing.binding_id != *bid {
                return Err(PushPlanError::InvalidRequest(
                    "binding_id 与当前桌面活动绑定不匹配，普通推送禁止静默换绑".into(),
                ));
            }
            if let (Some(ref ex_orig), Some(ref in_orig)) = (&existing.source_origin, &clean_origin)
            {
                if !ex_orig.eq_ignore_ascii_case(in_orig) {
                    return Err(PushPlanError::InvalidRequest(
                        "推送来源站点与已绑定 origin 不一致，普通推送禁止换绑".into(),
                    ));
                }
            }

            let next_seq = match req.seq {
                Some(in_seq) => {
                    if in_seq < existing.seq {
                        return Err(PushPlanError::StaleSequence {
                            current_seq: existing.seq,
                            incoming_seq: in_seq,
                            message: format!(
                                "推送序号已过期 (incoming={}, current={})",
                                in_seq, existing.seq
                            ),
                        });
                    }
                    in_seq
                }
                None => existing.seq.saturating_add(1),
            };

            existing.seq = next_seq;
            if existing.source_origin.is_none() {
                existing.source_origin = clean_origin;
            }
            if existing.source_host.is_none() {
                existing.source_host = clean_host;
            }
            existing.status = req.status;
            (bid.clone(), next_seq)
        } else {
            // 旧版 v1 / 无 binding_id 推送：
            // 1) 若该来源或套餐 ID 已存在有效撤销墓碑，严禁复活，返回 binding_revoked 并提示升级扩展
            if let Some(rev) = candidate.revocations.iter().rev().find(|r| {
                tombstone_matches_source(
                    r,
                    &norm_id,
                    clean_origin.as_deref(),
                    clean_host.as_deref(),
                )
            }) {
                return Err(PushPlanError::BindingRevoked {
                    revocation_version: rev.revocation_version,
                    binding_id: Some(rev.binding_id.clone()),
                    provider_id: norm_id,
                    origin: rev.origin.clone().or(clean_origin),
                    message: "该套餐已在智枢桌面端停止同步；检测到旧版网页桥推送缺少 binding_id，请升级浏览器扩展后重新绑定"
                        .into(),
                });
            }

            // 2) 若该套餐或同源站点已升级为 v2 显式绑定，拒绝缺少 binding_id 的旧协议含混覆盖
            let has_v2_conflict = candidate.items.values().any(|b| {
                !b.is_legacy_v1
                    && (b.status.id == norm_id
                        || (clean_origin.is_some()
                            && b.source_origin
                                .as_deref()
                                .zip(clean_origin.as_deref())
                                .is_some_and(|(a, c)| a.eq_ignore_ascii_case(c))))
            });
            if has_v2_conflict {
                return Err(PushPlanError::UpgradeRequired {
                    message: "该站点已启用 v2 绑定隔离协议，旧版无 binding_id 推送已被拦截，请升级网页桥扩展"
                        .into(),
                });
            }

            // 3) 兼容未撤销、未升级的旧版 v1 推送与单次手动同步
            if !candidate.items.contains_key(&norm_id) && candidate.items.len() >= MAX_PUSHED_PLANS {
                if let Some(oldest_key) = candidate
                    .items
                    .iter()
                    .min_by(|(ka, va), (kb, vb)| {
                        va.status
                            .updated_at_ms
                            .cmp(&vb.status.updated_at_ms)
                            .then_with(|| ka.cmp(kb))
                    })
                    .map(|(k, _)| k.clone())
                {
                    candidate.items.remove(&oldest_key);
                    evicted_provider_ids.push(oldest_key);
                }
            }

            let (bid, seq) = match candidate.items.get(&norm_id) {
                Some(prev) => (prev.binding_id.clone(), prev.seq.saturating_add(1)),
                None => (format!("legacy-v1-{}", norm_id), 1),
            };
            candidate.items.insert(
                norm_id.clone(),
                PushedPlanBinding {
                    binding_id: bid.clone(),
                    seq,
                    source_origin: clean_origin,
                    source_host: clean_host,
                    is_legacy_v1: true,
                    status: req.status,
                },
            );
            (bid, seq)
        };

        candidate.commit_version = guard.commit_version.saturating_add(1);
        self.persist_candidate_locked(&mut candidate)
            .map_err(|e| PushPlanError::Storage(e.to_string()))?;

        let commit_version = candidate.commit_version;
        *guard = candidate;

        Ok(PlanPushOutcome {
            binding_id: final_binding_id,
            provider_id: norm_id,
            seq: final_seq,
            updated_at_ms,
            evicted_provider_ids,
            commit_version,
        })
    }

    /// 桌面端停止同步并移除网页卡：原子移除活动绑定并落盘独立撤销墓碑（写盘失败绝不修改内存状态）。
    pub fn revoke_binding(
        &self,
        provider_id: &str,
        expected_binding_id: Option<&str>,
        fallback_origin: Option<&str>,
    ) -> Result<PlanRevokeOutcome, AppError> {
        let norm_id = provider_id.trim().to_ascii_lowercase();
        if !is_valid_plan_provider_id(&norm_id) {
            return Err(AppError::Config(
                "仅允许移除 webplan- 或 plan- 前缀的推送套餐 ID".into(),
            ));
        }
        let expected_bid = expected_binding_id
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(bid) = expected_bid {
            if !is_valid_binding_id(bid) {
                return Err(AppError::Config("指定的 binding_id 格式无效".into()));
            }
        }

        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if !guard.load_state.is_writable() {
            return Err(AppError::State(
                guard
                    .load_state
                    .warning_message()
                    .unwrap_or_else(|| "网页套餐存储不可写".into()),
            ));
        }

        if let Some(bid) = expected_bid {
            if let Some(active) = guard.items.get(&norm_id) {
                if active.binding_id != bid {
                    return Err(AppError::Config(format!(
                        "网页套餐「{}」当前活动 binding_id 不匹配，已取消删除以避免误伤新绑定",
                        norm_id
                    )));
                }
            }
        }

        let mut candidate = guard.clone();
        let removed_binding = candidate.items.remove(&norm_id);
        let now_ms = now_unix_ms();

        let rev_binding_id = removed_binding
            .as_ref()
            .map(|b| b.binding_id.clone())
            .or_else(|| expected_bid.map(str::to_string))
            .unwrap_or_else(|| format!("revoked-{}", norm_id));

        let rev_origin = removed_binding
            .as_ref()
            .and_then(|b| b.source_origin.clone())
            .or_else(|| normalize_plan_origin(fallback_origin, fallback_origin, None));

        let rev_host = removed_binding
            .as_ref()
            .and_then(|b| b.source_host.clone())
            .or_else(|| rev_origin.as_deref().and_then(normalize_host_str));

        let rev_ver = candidate.alloc_revocation_version();
        let revocation = PlanRevocationRecord {
            revocation_version: rev_ver,
            binding_id: rev_binding_id,
            provider_id: norm_id,
            origin: rev_origin,
            source_host: rev_host,
            revoked_at_ms: now_ms,
            acked: false,
            acked_at_ms: None,
            extension_stopped: false,
            permission_state: None,
            superseded: false,
        };
        candidate.revocations.push(revocation.clone());

        // 仅在历史已确认（acked）墓碑远超阈值时裁剪最早的已确认历史，绝不裁剪未确认墓碑
        if candidate.revocations.len() > MAX_ACKED_REVOCATIONS_HISTORY {
            let excess = candidate.revocations.len() - MAX_ACKED_REVOCATIONS_HISTORY;
            let mut pruned = 0usize;
            candidate.revocations.retain(|r| {
                if pruned < excess && r.acked && r.superseded {
                    pruned += 1;
                    false
                } else {
                    true
                }
            });
        }

        candidate.commit_version = guard.commit_version.saturating_add(1);
        self.persist_candidate_locked(&mut candidate)?;

        let commit_version = candidate.commit_version;
        *guard = candidate;

        Ok(PlanRevokeOutcome {
            removed_binding,
            revocation,
            commit_version,
        })
    }

    /// 处理扩展侧 `plan_sync.ack_revoke` 回执：精确匹配墓碑（绝不影响后续新建的活动绑定）。
    pub fn ack_revocation(
        &self,
        req: PlanRevokeAckRequest,
    ) -> Result<PlanRevokeAckOutcome, AppError> {
        let req_bid = req
            .binding_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(bid) = req_bid {
            if !is_valid_binding_id(bid) {
                return Err(AppError::Config("binding_id 格式无效".into()));
            }
        }
        let req_pid = req
            .provider_id
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        if let Some(ref pid) = req_pid {
            if !is_valid_plan_provider_id(pid) {
                return Err(AppError::Config("provider_id 格式无效".into()));
            }
        }
        let req_origin = req
            .origin
            .as_deref()
            .and_then(|o| normalize_plan_origin(Some(o), None, None));
        if req.revocation_version == 0 && req_bid.is_none() && req_pid.is_none() && req_origin.is_none() {
            return Err(AppError::Config(
                "撤销回执需提供正整数 revocation_version 或有效的绑定标识".into(),
            ));
        }
        let clean_perm = sanitize_permission_state(req.permission_state.as_deref());

        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if !guard.load_state.is_writable() {
            return Err(AppError::State(
                guard
                    .load_state
                    .warning_message()
                    .unwrap_or_else(|| "网页套餐存储不可写".into()),
            ));
        }

        let mut candidate = guard.clone();
        let target_opt = if req.revocation_version > 0 {
            candidate
                .revocations
                .iter_mut()
                .find(|r| r.revocation_version == req.revocation_version)
        } else {
            candidate.revocations.iter_mut().rev().find(|r| {
                if let Some(bid) = req_bid {
                    return r.binding_id == bid;
                }
                if let Some(ref pid) = req_pid {
                    if &r.provider_id == pid {
                        return true;
                    }
                }
                if let (Some(ref ro), Some(ref io)) = (&r.origin, &req_origin) {
                    if ro.eq_ignore_ascii_case(io) {
                        return true;
                    }
                }
                false
            })
        };

        let Some(target) = target_opt else {
            return Ok(PlanRevokeAckOutcome {
                matched: false,
                acked: false,
                revocation_version: req.revocation_version,
                stopped: req.stopped,
                permission_state: clean_perm,
                commit_version: guard.commit_version,
            });
        };

        if let Some(bid) = req_bid {
            if target.binding_id != bid {
                return Err(AppError::Config(
                    "回执 binding_id 与目标撤销版本不一致".into(),
                ));
            }
        } else {
            if let Some(ref pid) = req_pid {
                if &target.provider_id != pid {
                    return Err(AppError::Config(
                        "回执 provider_id 与目标撤销版本不一致".into(),
                    ));
                }
            }
            if let (Some(ref t_orig), Some(ref r_orig)) = (&target.origin, &req_origin) {
                if !t_orig.eq_ignore_ascii_case(r_orig) {
                    return Err(AppError::Config(
                        "回执 origin 与目标撤销版本不一致".into(),
                    ));
                }
            }
        }

        if target.origin.is_none() && req_origin.is_some() {
            target.origin = req_origin;
        }
        target.permission_state = Some(clean_perm.clone());
        if req.stopped {
            target.extension_stopped = true;
            target.acked = true;
            target.acked_at_ms = Some(now_unix_ms());
        }
        let is_acked = target.acked;
        let matched_ver = target.revocation_version;

        candidate.commit_version = guard.commit_version.saturating_add(1);
        self.persist_candidate_locked(&mut candidate)?;

        let commit_version = candidate.commit_version;
        *guard = candidate;

        Ok(PlanRevokeAckOutcome {
            matched: true,
            acked: is_acked,
            revocation_version: matched_ver,
            stopped: req.stopped,
            permission_state: clean_perm,
            commit_version,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::LimitWindowItem;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn mk_pushed(id: &str, label: &str, url: Option<&str>, ts: u64) -> LimitProviderStatus {
        LimitProviderStatus {
            id: id.into(),
            label: label.into(),
            status: "ok".into(),
            plan_label: Some("Pro".into()),
            windows: vec![LimitWindowItem {
                label: "7天窗口".into(),
                used_percent: 25.0,
                remaining_percent: 75.0,
                reset_at_unix: None,
                reset_text: String::new(),
                balance_text: Some("$15.00".into()),
                burn_rate_per_hour: None,
            }],
            error_message: None,
            updated_at_ms: ts,
            has_credential: true,
            credential_source: "browser_push".into(),
            unavailable_reason: None,
            billing_mode: "subscription".into(),
            native_balance: Some(15.0),
            native_currency: Some("USD".into()),
            console_url: url.map(str::to_string),
            cred_fingerprint: None,
        }
    }

    #[test]
    fn distinguishes_all_six_disk_load_states_and_protects_future_or_corrupted_files() {
        let dir = tempfile::tempdir().expect("tempdir");

        // 1. NotCreated
        let p_not_created = dir.path().join("not_created.json");
        let s1 = PushedPlanStore::open_disk(p_not_created.clone());
        assert_eq!(s1.load_state(), PushedStoreLoadState::NotCreated);
        assert!(s1.store_warning().is_none());
        assert!(!p_not_created.exists());

        // 2. ValidEmpty (v2)
        let p_empty = dir.path().join("valid_empty.json");
        fs::write(&p_empty, br#"{"version":2,"items":[],"revocations":[]}"#).unwrap();
        let s2 = PushedPlanStore::open_disk(p_empty);
        assert_eq!(s2.load_state(), PushedStoreLoadState::ValidEmpty);
        assert!(s2.store_warning().is_none());

        // 3. LegacyV1
        let p_v1 = dir.path().join("legacy_v1.json");
        let v1_item = mk_pushed(
            "webplan-od",
            "OpenDesign",
            Some("https://open-design.ai/cloud/dashboard"),
            1_700_000_000_000,
        );
        let v1_bytes = serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "items": [v1_item]
        }))
        .unwrap();
        fs::write(&p_v1, &v1_bytes).unwrap();
        let s3 = PushedPlanStore::open_disk(p_v1.clone());
        assert_eq!(s3.load_state(), PushedStoreLoadState::LegacyV1);
        assert_eq!(s3.list_active_limits().len(), 1);
        // Next mutation upgrades disk format to v2 seamlessly
        s3.revoke_binding("webplan-od", None, None)
            .expect("upgrade v1 to v2 on revoke");
        assert_eq!(s3.load_state(), PushedStoreLoadState::LoadedV2);
        let upgraded_json: Value =
            serde_json::from_slice(&fs::read(&p_v1).unwrap()).expect("valid v2 json");
        assert_eq!(upgraded_json["version"], 2);
        assert_eq!(upgraded_json["items"].as_array().unwrap().len(), 0);
        assert_eq!(upgraded_json["revocations"].as_array().unwrap().len(), 1);

        // 4. UnknownFutureVersion (version > 2) -> read-only isolation, never overwrites!
        let p_future = dir.path().join("future_v9.json");
        let future_raw = br#"{"version":9,"items":[],"future_secret_field":"keep_me_intact"}"#;
        fs::write(&p_future, future_raw).unwrap();
        let s4 = PushedPlanStore::open_disk(p_future.clone());
        assert_eq!(
            s4.load_state(),
            PushedStoreLoadState::UnknownFutureVersion(9)
        );
        assert!(s4.store_warning().is_some());
        assert!(s4
            .apply_push(PlanPushRequest {
                status: mk_pushed("webplan-new", "New", None, 100),
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://new.example.com".into()),
                source_host: Some("new.example.com".into()),
            })
            .is_err());
        assert_eq!(
            fs::read(&p_future).unwrap(),
            future_raw,
            "future version file must NEVER be overwritten"
        );

        // 5. Corrupted (invalid JSON and missing-fields object `{}`) -> preserves original file!
        for (idx, bad_bytes) in [
            &b"{not-valid-json"[..],
            &br#"{"unexpected":"missing_version_and_items"}"#[..],
            &br#"{"version":2,"items":[]}"#[..], // missing revocations
            &br#"{"version":0,"items":[]}"#[..],
        ]
        .into_iter()
        .enumerate()
        {
            let p_corrupt = dir.path().join(format!("corrupt_{}.json", idx));
            fs::write(&p_corrupt, bad_bytes).unwrap();
            let sc = PushedPlanStore::open_disk(p_corrupt.clone());
            assert!(
                matches!(sc.load_state(), PushedStoreLoadState::Corrupted(_)),
                "case {} expected Corrupted, got {:?}",
                idx,
                sc.load_state()
            );
            assert!(sc.store_warning().is_some());
            assert!(sc.revoke_binding("webplan-any", None, None).is_err());
            assert_eq!(
                fs::read(&p_corrupt).unwrap(),
                bad_bytes,
                "corrupted file {} must be preserved untouched",
                idx
            );
        }

        // 6. IoError (injected read error / directory instead of file)
        let s6 = PushedPlanStore::with_io(Arc::new(FnPushedStoreIo::new(
            || Err(AppError::Io("simulated permission denied".into())),
            |_| Ok(()),
        )));
        assert!(matches!(s6.load_state(), PushedStoreLoadState::IoError(_)));
        assert!(s6.store_warning().is_some());
        assert!(s6.revoke_binding("webplan-any", None, None).is_err());
    }

    #[test]
    fn write_failure_injection_never_advances_commit_version_or_mutates_memory() {
        let fail_writes = Arc::new(AtomicBool::new(false));
        let disk_buf: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));

        let r_buf = Arc::clone(&disk_buf);
        let w_buf = Arc::clone(&disk_buf);
        let w_fail = Arc::clone(&fail_writes);

        let store = PushedPlanStore::with_io(Arc::new(FnPushedStoreIo::new(
            move || match r_buf.lock().unwrap().clone() {
                Some(b) => Ok(RawStoreRead::Bytes(b)),
                None => Ok(RawStoreRead::NotFound),
            },
            move |bytes| {
                if w_fail.load(Ordering::SeqCst) {
                    return Err(AppError::Io("injected disk full error".into()));
                }
                *w_buf.lock().unwrap() = Some(bytes.to_vec());
                Ok(())
            },
        )));

        // First explicit bind succeeds -> commit_version = 1
        let out1 = store
            .apply_push(PlanPushRequest {
                status: mk_pushed(
                    "webplan-alpha",
                    "Alpha",
                    Some("https://alpha.example.com/billing"),
                    1000,
                ),
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://alpha.example.com".into()),
                source_host: Some("alpha.example.com".into()),
            })
            .expect("push 1 ok");
        assert_eq!(out1.commit_version, 1);
        assert_eq!(store.commit_version(), 1);
        assert_eq!(store.list_active_limits().len(), 1);

        // Inject write failure: both push and revoke must fail and leave version=1 & memory intact!
        fail_writes.store(true, Ordering::SeqCst);
        let err_push = store
            .apply_push(PlanPushRequest {
                status: mk_pushed("webplan-beta", "Beta", None, 2000),
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://beta.example.com".into()),
                source_host: Some("beta.example.com".into()),
            })
            .unwrap_err();
        assert!(matches!(err_push, PushPlanError::Storage(_)));
        assert_eq!(store.commit_version(), 1);
        assert_eq!(store.list_active_limits().len(), 1);
        assert_eq!(store.list_active_limits()[0].id, "webplan-alpha");

        let err_rev = store.revoke_binding("webplan-alpha", None, None).unwrap_err();
        assert!(err_rev.to_string().contains("injected disk full"));
        assert_eq!(store.commit_version(), 1);
        assert!(store.has_active_provider("webplan-alpha"));
        assert!(store.list_all_revocations().is_empty());
    }

    #[test]
    fn revocation_tombstones_survive_32_item_ordinary_card_eviction_and_rebind_isolates_old_ack() {
        let store = PushedPlanStore::new_in_memory();

        // Bind site A explicitly -> gets binding_id b1
        let b1 = store
            .apply_push(PlanPushRequest {
                status: mk_pushed(
                    "webplan-target",
                    "Target",
                    Some("https://target.example.com/usage"),
                    1000,
                ),
                binding_id: None,
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://target.example.com".into()),
                source_host: Some("target.example.com".into()),
            })
            .expect("bind b1");

        // Revoke site A -> tombstone v1 recorded
        let rev_out = store
            .revoke_binding("webplan-target", Some(&b1.binding_id), None)
            .expect("revoke b1");
        assert_eq!(rev_out.revocation.revocation_version, 1);

        // Ordinary push with old b1 OR legacy push without binding_id MUST be rejected with BindingRevoked
        let err_v2 = store
            .apply_push(PlanPushRequest {
                status: mk_pushed("webplan-target", "Target", None, 2000),
                binding_id: Some(b1.binding_id.clone()),
                seq: Some(2),
                explicit_bind: false,
                origin: Some("https://target.example.com".into()),
                source_host: Some("target.example.com".into()),
            })
            .unwrap_err();
        assert!(matches!(
            err_v2,
            PushPlanError::BindingRevoked {
                revocation_version: 1,
                ..
            }
        ));

        let err_legacy = store
            .apply_push(PlanPushRequest {
                status: mk_pushed("webplan-target", "Target", None, 2001),
                binding_id: None,
                seq: None,
                explicit_bind: false,
                origin: Some("https://target.example.com".into()),
                source_host: Some("target.example.com".into()),
            })
            .unwrap_err();
        assert!(matches!(
            err_legacy,
            PushPlanError::BindingRevoked {
                revocation_version: 1,
                ..
            }
        ));

        // Now push 33 OTHER ordinary cards to trigger 32-item eviction: tombstone MUST NOT be evicted!
        for i in 0..33u64 {
            store
                .apply_push(PlanPushRequest {
                    status: mk_pushed(
                        &format!("webplan-fill-{}", i),
                        &format!("Fill {}", i),
                        None,
                        3000 + i,
                    ),
                    binding_id: None,
                    seq: Some(1),
                    explicit_bind: true,
                    origin: Some(format!("https://fill-{}.example.com", i)),
                    source_host: Some(format!("fill-{}.example.com", i)),
                })
                .expect("fill push");
        }
        assert_eq!(store.list_active_limits().len(), MAX_PUSHED_PLANS);
        assert_eq!(store.list_all_revocations().len(), 1);
        assert_eq!(store.list_pending_revocation_notices().len(), 1);

        // Old b1 is STILL blocked after 33 evictions!
        assert!(matches!(
            store
                .apply_push(PlanPushRequest {
                    status: mk_pushed("webplan-target", "Target", None, 5000),
                    binding_id: Some(b1.binding_id.clone()),
                    seq: Some(3),
                    explicit_bind: false,
                    origin: Some("https://target.example.com".into()),
                    source_host: Some("target.example.com".into()),
                })
                .unwrap_err(),
            PushPlanError::BindingRevoked {
                revocation_version: 1,
                ..
            }
        ));

        // Rebind site A with explicit_bind: true (even passing old b1!) -> mints brand new b2
        let b2 = store
            .apply_push(PlanPushRequest {
                status: mk_pushed("webplan-target", "Target Rebound", None, 6000),
                binding_id: Some(b1.binding_id.clone()),
                seq: Some(1),
                explicit_bind: true,
                origin: Some("https://target.example.com".into()),
                source_host: Some("target.example.com".into()),
            })
            .expect("rebind b2");
        assert_ne!(b2.binding_id, b1.binding_id);

        // Late ack_revoke for old revocation_version=1 / b1 succeeds without affecting active b2!
        let ack = store
            .ack_revocation(PlanRevokeAckRequest {
                binding_id: Some(b1.binding_id.clone()),
                provider_id: Some("webplan-target".into()),
                origin: Some("https://target.example.com".into()),
                revocation_version: 1,
                stopped: true,
                permission_state: Some("revoked".into()),
            })
            .expect("ack old b1");
        assert!(ack.matched && ack.acked);
        assert!(store.has_active_binding("webplan-target", Some(&b2.binding_id)));

        // Ordinary update on new b2 succeeds, while old b1 remains revoked!
        store
            .apply_push(PlanPushRequest {
                status: mk_pushed("webplan-target", "Target Rebound v2", None, 7000),
                binding_id: Some(b2.binding_id.clone()),
                seq: Some(2),
                explicit_bind: false,
                origin: Some("https://target.example.com".into()),
                source_host: Some("target.example.com".into()),
            })
            .expect("update b2 ok");
        assert!(matches!(
            store
                .apply_push(PlanPushRequest {
                    status: mk_pushed("webplan-target", "Stale b1", None, 8000),
                    binding_id: Some(b1.binding_id),
                    seq: Some(99),
                    explicit_bind: false,
                    origin: Some("https://target.example.com".into()),
                    source_host: Some("target.example.com".into()),
                })
                .unwrap_err(),
            PushPlanError::BindingRevoked {
                revocation_version: 1,
                ..
            }
        ));
    }
}
