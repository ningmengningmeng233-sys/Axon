//! 多开管理器共享 DTO、枚举、常量与 IPC 请求/响应契约定义。

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

pub const SCHEMA_VERSION: u32 = 1;
pub const INSTANCES_STORE_FILE: &str = "multi_instances.json";
pub const OWNER_MARKER_FILE: &str = ".axon-instance-owner.json";
pub const LOCKS_DIR_NAME: &str = "locks";
pub const ZCODE_BACKUPS_DIR_NAME: &str = "zcode_backups";
pub const LAUNCH_INSTANCE_FLAG: &str = "--launch-instance";
pub const REPAIR_PLAN_TTL_MS: u64 = 300_000;
pub const LAUNCH_LOCK_STALE_MS: u64 = 15_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterTier {
    Tier1VscodeElectron,
    Tier2DedicatedEnv,
    Tier3CliTerminal,
    Tier4CustomTemplate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallMode {
    Standard,
    Portable,
    Cli,
    AppBundle,
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupportStatus {
    Pass,
    Limited,
    Unsupported,
    Untested,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstanceRuntimeStatus {
    Running,
    Stopped,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnershipVerifyState {
    Verified,
    MissingMarker,
    Mismatch,
    RootMissing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutHealthState {
    Healthy,
    Missing,
    BrokenTarget,
    BrokenArgs,
    StaleInstanceId,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueSeverity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthIssue {
    pub code: String,
    pub severity: IssueSeverity,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl HealthIssue {
    pub fn new(
        code: impl Into<String>,
        severity: IssueSeverity,
        message: impl Into<String>,
        detail: Option<String>,
    ) -> Self {
        Self {
            code: code.into(),
            severity,
            message: message.into(),
            detail,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompatibilityMatrixEntry {
    pub concurrent_launch: SupportStatus,
    pub config_isolation: SupportStatus,
    pub account_isolation: SupportStatus,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsolationLayout {
    pub config_rel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions_rel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_rel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_rel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_rel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules_rel: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterCatalogItem {
    pub adapter_id: String,
    pub display_name: String,
    pub tier: AdapterTier,
    pub install_mode: InstallMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_binary_path: Option<String>,
    pub detected_portable_trap: bool,
    pub rules_capable: bool,
    pub supports_workspace_arg: bool,
    pub isolation_layout: IsolationLayout,
    pub allowed_arg_prefixes: Vec<String>,
    pub allowed_env_keys: Vec<String>,
    pub known_limitations: Vec<String>,
    pub risk_notes: Vec<String>,
    pub win_compat: CompatibilityMatrixEntry,
    pub mac_compat: CompatibilityMatrixEntry,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryIdentity {
    pub path: String,
    pub file_size: u64,
    pub modified_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256_prefix: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceRecord {
    pub instance_id: String,
    pub adapter_id: String,
    pub display_index: u32,
    pub name: String,
    pub root_dir: String,
    pub binary_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_identity: Option<BinaryIdentity>,
    #[serde(default)]
    pub custom_args: Vec<String>,
    #[serde(default)]
    pub custom_env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_launched_at_ms: Option<u64>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstancesStoreFile {
    pub schema_version: u32,
    pub next_display_index: u32,
    #[serde(default)]
    pub instances: Vec<InstanceRecord>,
}

impl Default for InstancesStoreFile {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            next_display_index: 2,
            instances: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceOwnerMarker {
    pub schema_version: u32,
    pub instance_id: String,
    pub adapter_id: String,
    pub created_at_ms: u64,
}

/// 裁决 5：跨窗只读摘要（`MainOrDash`），严禁包含自定义名称、账号、路径、正文、环境变量、备份、计划。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceSummaryItem {
    pub instance_id: String,
    pub adapter_id: String,
    pub display_index: u32,
    pub status: InstanceRuntimeStatus,
    pub rules_capable: bool,
}

/// 规则中心按 `instance_id` 后端重新解析出的实例专属规则定位信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceRuleTarget {
    pub instance_id: String,
    pub adapter_id: String,
    pub display_index: u32,
    pub rules_file_path: PathBuf,
    pub rules_root_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightRequest {
    pub adapter_id: String,
    pub name: String,
    pub root_dir: String,
    #[serde(default)]
    pub binary_path: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub custom_args: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub custom_env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreflightReport {
    pub ok: bool,
    pub adapter_id: String,
    pub install_mode: InstallMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_binary_path: Option<String>,
    pub planned_dirs: Vec<String>,
    pub planned_args: Vec<String>,
    pub planned_env_keys: Vec<String>,
    pub issues: Vec<HealthIssue>,
    pub requires_zcode_repair: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zcode_audit: Option<ZcodeAuditReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateInstanceRequest {
    pub adapter_id: String,
    pub name: String,
    pub root_dir: String,
    #[serde(default)]
    pub binary_path: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub custom_args: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub custom_env: BTreeMap<String, String>,
    #[serde(default)]
    pub create_shortcut: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateInstanceAction {
    Rename,
    RelocateBinary,
    RelocateRoot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInstanceRequest {
    pub instance_id: String,
    pub action: UpdateInstanceAction,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub binary_path: Option<String>,
    #[serde(default)]
    pub root_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchInstanceRequest {
    pub instance_id: String,
    #[serde(default)]
    pub workspace_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchInstanceResult {
    pub instance_id: String,
    pub adapter_id: String,
    pub pid: u32,
    pub detached: bool,
    pub request_ms: u64,
    pub ownership_note: String,
    pub used_args: Vec<String>,
    pub used_env_keys: Vec<String>,
    pub resolved_binary_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HealthCheckRequest {
    #[serde(default)]
    pub instance_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutStatus {
    pub state: ShortcutHealthState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
    #[serde(default)]
    pub issues: Vec<HealthIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LandingCheck {
    pub label: String,
    pub path: String,
    pub exists: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceHealthReport {
    pub instance_id: String,
    pub adapter_id: String,
    pub display_index: u32,
    pub runtime_status: InstanceRuntimeStatus,
    pub pid_verified: bool,
    pub pid_attribution_note: String,
    pub ownership_state: OwnershipVerifyState,
    pub binary_exists: bool,
    pub binary_identity_changed: bool,
    pub shortcut_status: ShortcutStatus,
    pub vscode_portable_trap: bool,
    pub landing_checks: Vec<LandingCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zcode_audit: Option<ZcodeAuditReport>,
    pub issues: Vec<HealthIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceViewItem {
    pub record: InstanceRecord,
    pub adapter_tier: AdapterTier,
    pub rules_capable: bool,
    pub health: InstanceHealthReport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutActionKind {
    Create,
    Rebuild,
    Inspect,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutActionRequest {
    pub instance_id: String,
    pub action: ShortcutActionKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutActionResult {
    pub instance_id: String,
    pub action: ShortcutActionKind,
    pub status: ShortcutStatus,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveInstanceRequest {
    pub instance_id: String,
    #[serde(default)]
    pub move_data_to_trash: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveInstanceResult {
    pub instance_id: String,
    pub removed_record: bool,
    pub removed_shortcut: bool,
    pub trashed_data_dir: bool,
    pub preserved_data_dir: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZcodeEnvVarCheck {
    pub key: String,
    pub expected_value: String,
    pub valid: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZcodeAuditReport {
    pub setting_path: String,
    pub setting_exists: bool,
    pub setting_valid_json: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configured_data_base_dir: Option<String>,
    pub redirect_conflict: bool,
    #[serde(default)]
    pub conflicting_instances: Vec<String>,
    #[serde(default)]
    pub env_checks: Vec<ZcodeEnvVarCheck>,
    pub zcode_running: bool,
    #[serde(default)]
    pub issues: Vec<HealthIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ZcodeRepairPreviewRequest {
    #[serde(default)]
    pub instance_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZcodeRepairPreview {
    pub repair_plan_id: String,
    pub expires_at_ms: u64,
    pub setting_path: String,
    pub original_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_data_base_dir: Option<String>,
    pub new_effective_dir: String,
    pub history_impact: String,
    pub zcode_running: bool,
    pub can_apply: bool,
    pub blocking_reasons: Vec<String>,
    pub diff_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZcodeRepairApplyRequest {
    pub repair_plan_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZcodeRepairApplyResult {
    pub applied: bool,
    pub backup_id: String,
    pub backup_path: String,
    pub setting_path: String,
    pub before_sha256: String,
    pub after_sha256: String,
    pub rolled_back: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZcodeRepairRestoreRequest {
    pub backup_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZcodeBackupSummary {
    pub backup_id: String,
    pub created_at_ms: u64,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZcodeRepairRestoreResult {
    pub restored: bool,
    pub backup_id: String,
    pub setting_path: String,
    pub restored_sha256: String,
    pub message: String,
}
