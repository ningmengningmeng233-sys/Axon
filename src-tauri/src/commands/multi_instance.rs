//! 通用 AI 客户端多开管理器 IPC 适配命令层（`#[cfg(feature = "multi-instance")]`）。
//!
//! 职责：
//! - `multi_instance_list_summary` 为 `MainOrDash` + 随包来源校验，仅返回 5 项非敏感摘要字段；
//! - 其余 12 个实例生命周期、快捷方式、删除与 ZCode 修复命令严格限定 `MainOnly` + `verify_main_only_window`；
//! - 将 `crate::multi_instance` 内部模型精准映射为 `src/shared/ipc/types.ts` 契约 DTO（零字段漂移）。

use super::spawn_blocking_ipc;
use crate::infra::time::now_unix_ms;
use crate::multi_instance::{
    AdapterCatalogItem, AdapterTier, CreateInstanceRequest, HealthCheckRequest, HealthIssue,
    InstallMode, InstanceHealthReport, InstanceRuntimeStatus, InstanceSummaryItem,
    InstanceViewItem, IssueSeverity, LaunchInstanceRequest, OwnershipVerifyState,
    PreflightReport, PreflightRequest, RemoveInstanceRequest, ShortcutActionKind,
    ShortcutActionRequest, ShortcutHealthState, SupportStatus, UpdateInstanceAction,
    UpdateInstanceRequest, ZcodeBackupSummary, ZcodeRepairApplyRequest,
    ZcodeRepairPreviewRequest, ZcodeRepairRestoreRequest,
};
use crate::security::window_origin::{verify_app_command_window, verify_main_only_window};
use crate::state::AppRuntimeState;
use crate::AppError;
use axon_core::ipc_error::FusionErrorCode;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;
use tauri::WebviewWindow;

// ── 窗口与来源校验 ──

fn verify_main_only_mi_window(window: &WebviewWindow) -> Result<(), AppError> {
    verify_main_only_window(
        window,
        "多开管理器写操作与敏感体检仅允许主控制面板（main）调用",
        FusionErrorCode::Denied,
    )
    .map_err(|e| AppError::Security(e.message))
}

fn verify_main_or_dash_mi_summary_window(window: &WebviewWindow) -> Result<(), AppError> {
    verify_app_command_window(
        window,
        true,
        "多开只读摘要仅允许主控制面板或宽窗仪表板调用",
        FusionErrorCode::Denied,
    )
    .map_err(|e| AppError::Security(e.message))
}

// ── 前端契约 DTO（严格对齐 src/shared/ipc/types.ts §3.3） ──

#[derive(Debug, Clone, Serialize)]
pub struct MultiInstanceAdapterResp {
    pub adapter_id: String,
    pub label: String,
    pub tier: u8,
    pub tier_label: &'static str,
    pub platform_support: String,
    pub install_kind: &'static str,
    pub detected_path: Option<String>,
    pub capabilities: Vec<String>,
    pub limitations: Vec<String>,
    pub rules_capable: bool,
    pub supports_workspace_arg: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hard_lock_warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub macos_keychain_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MultiInstanceHealthIssueResp {
    pub code: String,
    pub severity: &'static str,
    pub title: String,
    pub detail: String,
    pub can_repair_zcode: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct MultiInstanceRecordResp {
    pub instance_id: String,
    pub adapter_id: String,
    pub adapter_label: String,
    pub display_index: u32,
    pub name: String,
    pub root_dir: String,
    pub binary_path: Option<String>,
    pub status: &'static str,
    pub pid: Option<u32>,
    pub ownership_verified: bool,
    pub shortcut_status: &'static str,
    pub shortcut_path: Option<String>,
    pub rules_capable: bool,
    pub health_issues: Vec<MultiInstanceHealthIssueResp>,
    pub last_launch_ms: Option<u64>,
    pub created_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MultiInstancePreflightResultResp {
    pub ok: bool,
    pub blockers: Vec<String>,
    pub warnings: Vec<String>,
    pub normalized_root_dir: String,
    pub resolved_binary_path: Option<String>,
    pub portable_override_detected: bool,
    pub zcode_conflict_detected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zcode_conflict_detail: Option<String>,
    pub plan_steps: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MultiInstanceCreateResultResp {
    pub instance: MultiInstanceRecordResp,
    pub shortcut_created: bool,
    pub shortcut_error: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MultiInstanceLaunchResultResp {
    pub instance_id: String,
    pub pid: Option<u32>,
    pub request_ms: u64,
    pub launched_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MultiInstanceHealthReportItemResp {
    pub instance_id: String,
    pub status: &'static str,
    pub issues: Vec<MultiInstanceHealthIssueResp>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MultiInstanceHealthReportResp {
    pub checked_at_ms: u64,
    pub items: Vec<MultiInstanceHealthReportItemResp>,
    pub zcode_main_issues: Vec<MultiInstanceHealthIssueResp>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MultiInstanceShortcutResultResp {
    pub ok: bool,
    pub action: ShortcutActionKind,
    pub shortcut_path: Option<String>,
    pub status: &'static str,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MultiInstanceRemoveResultResp {
    pub removed: bool,
    pub data_moved_to_trash: bool,
    pub data_preserved: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ZcodeRepairPreviewResp {
    pub repair_plan_id: Option<String>,
    pub needs_repair: bool,
    pub setting_path: Option<String>,
    pub old_data_base_dir: Option<String>,
    pub new_data_base_dir: Option<String>,
    pub history_impact: String,
    pub zcode_running: bool,
    pub ownership_confirmed: bool,
    pub can_apply: bool,
    pub blockers: Vec<String>,
    pub available_backups: Vec<ZcodeBackupSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ZcodeRepairApplyResultResp {
    pub ok: bool,
    pub backup_id: Option<String>,
    pub rolled_back: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ZcodeRepairRestoreResultResp {
    pub ok: bool,
    pub backup_id: String,
    pub message: String,
}

// ── 映射辅助函数 ──

fn map_tier(tier: AdapterTier) -> (u8, &'static str) {
    match tier {
        AdapterTier::Tier1VscodeElectron => (1, "Tier 1 · Electron / VS Code 参数隔离"),
        AdapterTier::Tier2DedicatedEnv => (2, "Tier 2 · 专用隔离环境变量"),
        AdapterTier::Tier3CliTerminal => (3, "Tier 3 · CLI 终端独立配置根"),
        AdapterTier::Tier4CustomTemplate => (4, "Tier 4 · 受限自定义模板"),
    }
}

fn map_install_mode(mode: InstallMode) -> &'static str {
    match mode {
        InstallMode::Standard | InstallMode::Cli | InstallMode::AppBundle => "standard",
        InstallMode::Portable => "portable",
        InstallMode::Missing => "missing",
    }
}

fn map_runtime_status(s: InstanceRuntimeStatus) -> &'static str {
    match s {
        InstanceRuntimeStatus::Running => "running",
        InstanceRuntimeStatus::Stopped => "stopped",
        InstanceRuntimeStatus::Unknown => "unknown",
    }
}

fn map_shortcut_state(s: ShortcutHealthState) -> &'static str {
    match s {
        ShortcutHealthState::Healthy => "ok",
        ShortcutHealthState::Missing => "missing",
        ShortcutHealthState::Unsupported => "unsupported",
        ShortcutHealthState::BrokenTarget
        | ShortcutHealthState::BrokenArgs
        | ShortcutHealthState::StaleInstanceId => "stale",
    }
}

fn map_health_issue(i: HealthIssue) -> MultiInstanceHealthIssueResp {
    let severity = match i.severity {
        IssueSeverity::Info => "ok",
        IssueSeverity::Warning => "warn",
        IssueSeverity::Error => "err",
    };
    let can_repair_zcode = i.code.starts_with("ZCODE_");
    let detail = i.detail.unwrap_or_else(|| i.message.clone());
    MultiInstanceHealthIssueResp {
        code: i.code,
        severity,
        title: i.message,
        detail,
        can_repair_zcode,
    }
}

fn map_adapter_catalog_item(item: AdapterCatalogItem) -> MultiInstanceAdapterResp {
    let (tier, tier_label) = map_tier(item.tier);
    let win_ok = item.win_compat.concurrent_launch != SupportStatus::Unsupported;
    let mac_ok = item.mac_compat.concurrent_launch != SupportStatus::Unsupported;
    let platform_support = match (win_ok, mac_ok) {
        (true, true) => "Windows / macOS".to_string(),
        (true, false) => "Windows".to_string(),
        (false, true) => "macOS".to_string(),
        (false, false) => "受限".to_string(),
    };

    let mut capabilities = vec!["独立配置目录".to_string()];
    if item.isolation_layout.extensions_rel.is_some() {
        capabilities.push("独立扩展目录".to_string());
    }
    if item.rules_capable {
        capabilities.push("专属规则联动".to_string());
    }
    if item.supports_workspace_arg {
        capabilities.push("工作区直开".to_string());
    }

    let mut limitations = item.known_limitations;
    for note in &item.risk_notes {
        if !limitations.contains(note) {
            limitations.push(note.clone());
        }
    }

    let hard_lock_warning = if item.detected_portable_trap {
        Some("检测到同级 data/ 便携目录，将覆盖 --user-data-dir 导致串号".to_string())
    } else {
        item.risk_notes
            .iter()
            .find(|n| n.contains("单实例") || n.contains("锁") || n.contains("串号"))
            .cloned()
    };

    let macos_keychain_warning = if item.mac_compat.notes.contains("钥匙串")
        || item.mac_compat.notes.to_ascii_lowercase().contains("keychain")
    {
        Some(item.mac_compat.notes.clone())
    } else {
        None
    };

    MultiInstanceAdapterResp {
        adapter_id: item.adapter_id,
        label: item.display_name,
        tier,
        tier_label,
        platform_support,
        install_kind: map_install_mode(item.install_mode),
        detected_path: item.detected_binary_path,
        capabilities,
        limitations,
        rules_capable: item.rules_capable,
        supports_workspace_arg: item.supports_workspace_arg,
        hard_lock_warning,
        macos_keychain_warning,
    }
}

fn build_adapter_label_map(state: &AppRuntimeState) -> HashMap<String, String> {
    state
        .multi_instance
        .catalog()
        .into_iter()
        .map(|c| (c.adapter_id, c.display_name))
        .collect()
}

fn map_instance_view(
    view: InstanceViewItem,
    label_map: &HashMap<String, String>,
) -> MultiInstanceRecordResp {
    let adapter_label = label_map
        .get(&view.record.adapter_id)
        .cloned()
        .unwrap_or_else(|| view.record.adapter_id.clone());
    let binary_path = if view.record.binary_path.trim().is_empty() {
        None
    } else {
        Some(view.record.binary_path)
    };
    let ownership_verified = view.health.ownership_state == OwnershipVerifyState::Verified;
    let status = map_runtime_status(view.health.runtime_status);
    let shortcut_status = map_shortcut_state(view.health.shortcut_status.state);
    let health_issues = view
        .health
        .issues
        .into_iter()
        .map(map_health_issue)
        .collect();

    MultiInstanceRecordResp {
        instance_id: view.record.instance_id,
        adapter_id: view.record.adapter_id,
        adapter_label,
        display_index: view.record.display_index,
        name: view.record.name,
        root_dir: view.record.root_dir,
        binary_path,
        status,
        pid: view.record.last_pid,
        ownership_verified,
        shortcut_status,
        shortcut_path: view.record.shortcut_path,
        rules_capable: view.rules_capable,
        health_issues,
        last_launch_ms: view.record.last_launched_at_ms,
        created_at_ms: Some(view.record.created_at_ms),
    }
}

fn map_preflight_report(
    rep: PreflightReport,
    raw_root_dir: &str,
) -> MultiInstancePreflightResultResp {
    let mut blockers = Vec::new();
    let mut warnings = Vec::new();
    let mut portable_override_detected = rep.install_mode == InstallMode::Portable;

    for issue in &rep.issues {
        if issue.code.contains("PORTABLE") {
            portable_override_detected = true;
        }
        if issue.severity == IssueSeverity::Error
            && issue.code != "ZCODE_DATABASEDIR_REDIRECT_CONFLICT"
        {
            blockers.push(issue.message.clone());
        } else {
            warnings.push(issue.message.clone());
        }
    }

    let zcode_conflict_detail = rep.zcode_audit.as_ref().and_then(|za| {
        if za.redirect_conflict {
            za.issues
                .iter()
                .find(|i| i.code == "ZCODE_DATABASEDIR_REDIRECT_CONFLICT")
                .map(|i| i.message.clone())
                .or_else(|| Some("检测到 ZCode 主配置 dataBaseDir 重定向冲突".to_string()))
        } else {
            None
        }
    });

    let normalized_root_dir = rep
        .planned_dirs
        .first()
        .and_then(|d| Path::new(d).parent())
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| raw_root_dir.trim().to_string());

    let mut plan_steps = Vec::new();
    for dir in &rep.planned_dirs {
        plan_steps.push(format!("初始化隔离目录: {}", dir));
    }
    if !rep.planned_args.is_empty() {
        plan_steps.push(format!("启动隔离参数: {}", rep.planned_args.join(" ")));
    }
    if !rep.planned_env_keys.is_empty() {
        plan_steps.push(format!(
            "注入隔离环境变量: {}",
            rep.planned_env_keys.join(", ")
        ));
    }

    MultiInstancePreflightResultResp {
        ok: rep.ok,
        blockers,
        warnings,
        normalized_root_dir,
        resolved_binary_path: rep.resolved_binary_path,
        portable_override_detected,
        zcode_conflict_detected: rep.requires_zcode_repair,
        zcode_conflict_detail,
        plan_steps,
    }
}

// ── 13 个多开管理器 IPC 命令实现 ──

/// 1) `multi_instance_list_summary`（`MainOrDash` + 随包来源校验，零敏感字段）
pub async fn multi_instance_list_summary(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
) -> Result<Vec<InstanceSummaryItem>, AppError> {
    verify_main_or_dash_mi_summary_window(&window)?;
    spawn_blocking_ipc(move || state.multi_instance.list_summary()).await
}

/// 2) `multi_instance_catalog`（`MainOnly`）
pub async fn multi_instance_catalog(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
) -> Result<Vec<MultiInstanceAdapterResp>, AppError> {
    verify_main_only_mi_window(&window)?;
    spawn_blocking_ipc(move || {
        Ok(state
            .multi_instance
            .catalog()
            .into_iter()
            .map(map_adapter_catalog_item)
            .collect())
    })
    .await
}

/// 3) `multi_instance_list`（`MainOnly`）
pub async fn multi_instance_list(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
) -> Result<Vec<MultiInstanceRecordResp>, AppError> {
    verify_main_only_mi_window(&window)?;
    spawn_blocking_ipc(move || {
        let label_map = build_adapter_label_map(&state);
        let views = state.multi_instance.list()?;
        Ok(views
            .into_iter()
            .map(|v| map_instance_view(v, &label_map))
            .collect())
    })
    .await
}

/// 4) `multi_instance_preflight`（`MainOnly`）
#[allow(clippy::too_many_arguments)]
pub async fn multi_instance_preflight(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    adapter_id: String,
    name: String,
    root_dir: String,
    binary_path: Option<String>,
    custom_args: Option<Vec<String>>,
    custom_env: Option<BTreeMap<String, String>>,
) -> Result<MultiInstancePreflightResultResp, AppError> {
    verify_main_only_mi_window(&window)?;
    spawn_blocking_ipc(move || {
        let raw_root = root_dir.clone();
        let rep = state.multi_instance.preflight(PreflightRequest {
            adapter_id,
            name,
            root_dir,
            binary_path,
            custom_args: custom_args.unwrap_or_default(),
            custom_env: custom_env.unwrap_or_default(),
        })?;
        Ok(map_preflight_report(rep, &raw_root))
    })
    .await
}

/// 5) `multi_instance_create`（`MainOnly`）
#[allow(clippy::too_many_arguments)]
pub async fn multi_instance_create(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    adapter_id: String,
    name: String,
    root_dir: String,
    binary_path: Option<String>,
    custom_args: Option<Vec<String>>,
    custom_env: Option<BTreeMap<String, String>>,
    create_shortcut: bool,
) -> Result<MultiInstanceCreateResultResp, AppError> {
    verify_main_only_mi_window(&window)?;
    spawn_blocking_ipc(move || {
        let label_map = build_adapter_label_map(&state);
        let view = state.multi_instance.create(CreateInstanceRequest {
            adapter_id,
            name,
            root_dir,
            binary_path,
            custom_args: custom_args.unwrap_or_default(),
            custom_env: custom_env.unwrap_or_default(),
            create_shortcut,
        })?;
        let shortcut_created = create_shortcut && view.record.shortcut_path.is_some();
        let warnings: Vec<String> = view
            .health
            .issues
            .iter()
            .filter(|i| i.severity != IssueSeverity::Info)
            .map(|i| i.message.clone())
            .collect();
        let instance = map_instance_view(view, &label_map);
        Ok(MultiInstanceCreateResultResp {
            instance,
            shortcut_created,
            shortcut_error: None,
            warnings,
        })
    })
    .await
}

/// 6) `multi_instance_update`（`MainOnly`）
pub async fn multi_instance_update(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    instance_id: String,
    action: UpdateInstanceAction,
    name: Option<String>,
    binary_path: Option<String>,
    root_dir: Option<String>,
) -> Result<MultiInstanceRecordResp, AppError> {
    verify_main_only_mi_window(&window)?;
    spawn_blocking_ipc(move || {
        let label_map = build_adapter_label_map(&state);
        let view = state.multi_instance.update(UpdateInstanceRequest {
            instance_id,
            action,
            name,
            binary_path,
            root_dir,
        })?;
        Ok(map_instance_view(view, &label_map))
    })
    .await
}

/// 7) `multi_instance_launch`（`MainOnly`）
pub async fn multi_instance_launch(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    instance_id: String,
    workspace_dir: Option<String>,
) -> Result<MultiInstanceLaunchResultResp, AppError> {
    verify_main_only_mi_window(&window)?;
    spawn_blocking_ipc(move || {
        let res = state.multi_instance.launch(LaunchInstanceRequest {
            instance_id,
            workspace_dir,
        })?;
        Ok(MultiInstanceLaunchResultResp {
            instance_id: res.instance_id,
            pid: Some(res.pid),
            request_ms: res.request_ms,
            launched_at_ms: now_unix_ms(),
            warning: Some(res.ownership_note),
        })
    })
    .await
}

/// 8) `multi_instance_health_check`（`MainOnly`）
pub async fn multi_instance_health_check(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    instance_id: Option<String>,
) -> Result<MultiInstanceHealthReportResp, AppError> {
    verify_main_only_mi_window(&window)?;
    spawn_blocking_ipc(move || {
        let reports: Vec<InstanceHealthReport> = state
            .multi_instance
            .health_check(HealthCheckRequest { instance_id })?;
        let items: Vec<MultiInstanceHealthReportItemResp> = reports
            .into_iter()
            .map(|r| MultiInstanceHealthReportItemResp {
                instance_id: r.instance_id,
                status: map_runtime_status(r.runtime_status),
                issues: r.issues.into_iter().map(map_health_issue).collect(),
            })
            .collect();
        let zcode_main_issues = state
            .multi_instance
            .audit_zcode_main()
            .map(|z| z.issues.into_iter().map(map_health_issue).collect())
            .unwrap_or_default();
        Ok(MultiInstanceHealthReportResp {
            checked_at_ms: now_unix_ms(),
            items,
            zcode_main_issues,
        })
    })
    .await
}

/// 9) `multi_instance_shortcut_action`（`MainOnly`）
pub async fn multi_instance_shortcut_action(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    instance_id: String,
    action: ShortcutActionKind,
) -> Result<MultiInstanceShortcutResultResp, AppError> {
    verify_main_only_mi_window(&window)?;
    spawn_blocking_ipc(move || {
        let res = state
            .multi_instance
            .shortcut_action(ShortcutActionRequest {
                instance_id,
                action,
            })?;
        let ok = match action {
            ShortcutActionKind::Remove => true,
            ShortcutActionKind::Inspect => true,
            ShortcutActionKind::Create | ShortcutActionKind::Rebuild => {
                res.status.state == ShortcutHealthState::Healthy
            }
        };
        Ok(MultiInstanceShortcutResultResp {
            ok,
            action: res.action,
            shortcut_path: res.status.shortcut_path,
            status: map_shortcut_state(res.status.state),
            message: res.message,
        })
    })
    .await
}

/// 10) `multi_instance_remove`（`MainOnly`）
pub async fn multi_instance_remove(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    instance_id: String,
    move_data_to_trash: bool,
) -> Result<MultiInstanceRemoveResultResp, AppError> {
    verify_main_only_mi_window(&window)?;
    spawn_blocking_ipc(move || {
        let res = state.multi_instance.remove(RemoveInstanceRequest {
            instance_id,
            move_data_to_trash,
        })?;
        Ok(MultiInstanceRemoveResultResp {
            removed: res.removed_record,
            data_moved_to_trash: res.trashed_data_dir,
            data_preserved: res.preserved_data_dir,
            message: res.message,
        })
    })
    .await
}

/// 11) `multi_instance_zcode_repair_preview`（`MainOnly`）
pub async fn multi_instance_zcode_repair_preview(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    instance_id: Option<String>,
) -> Result<ZcodeRepairPreviewResp, AppError> {
    verify_main_only_mi_window(&window)?;
    spawn_blocking_ipc(move || {
        let p = state
            .multi_instance
            .zcode_repair_preview(ZcodeRepairPreviewRequest { instance_id })?;
        let available_backups = state.multi_instance.list_zcode_backups();
        let needs_repair = p.old_data_base_dir.is_some();
        let ownership_confirmed = !p
            .blocking_reasons
            .iter()
            .any(|r| r.contains("归属") || r.contains("符号链接") || r.contains("损坏"));
        let repair_plan_id = if p.repair_plan_id.is_empty() {
            None
        } else {
            Some(p.repair_plan_id)
        };
        Ok(ZcodeRepairPreviewResp {
            repair_plan_id,
            needs_repair,
            setting_path: Some(p.setting_path),
            old_data_base_dir: p.old_data_base_dir,
            new_data_base_dir: Some(p.new_effective_dir),
            history_impact: p.history_impact,
            zcode_running: p.zcode_running,
            ownership_confirmed,
            can_apply: p.can_apply,
            blockers: p.blocking_reasons,
            available_backups,
        })
    })
    .await
}

/// 12) `multi_instance_zcode_repair_apply`（`MainOnly`）
pub async fn multi_instance_zcode_repair_apply(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    repair_plan_id: String,
) -> Result<ZcodeRepairApplyResultResp, AppError> {
    verify_main_only_mi_window(&window)?;
    spawn_blocking_ipc(move || {
        let res = state
            .multi_instance
            .zcode_repair_apply(ZcodeRepairApplyRequest { repair_plan_id })?;
        let backup_id = if res.backup_id.is_empty() {
            None
        } else {
            Some(res.backup_id)
        };
        Ok(ZcodeRepairApplyResultResp {
            ok: res.applied,
            backup_id,
            rolled_back: res.rolled_back,
            message: res.message,
        })
    })
    .await
}

/// 13) `multi_instance_zcode_repair_restore`（`MainOnly`）
pub async fn multi_instance_zcode_repair_restore(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    backup_id: String,
) -> Result<ZcodeRepairRestoreResultResp, AppError> {
    verify_main_only_mi_window(&window)?;
    spawn_blocking_ipc(move || {
        let res = state
            .multi_instance
            .zcode_repair_restore(ZcodeRepairRestoreRequest { backup_id })?;
        Ok(ZcodeRepairRestoreResultResp {
            ok: res.restored,
            backup_id: res.backup_id,
            message: res.message,
        })
    })
    .await
}
