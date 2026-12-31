//! 通用 Agent 规则与提示词中心 IPC 适配命令层（`#[cfg(feature = "agent-rules")]`）。
//!
//! 职责：
//! - 严守窗口 ACL 与随包页面来源校验（`open_dashboard_rules` 为 `MainOnly`，其余 16 个命令全部 `DashOnly`）；
//! - 自动同步多开实例挂载点（当同时启用 `multi-instance` 特性时）；
//! - 将 `crate::agent_rules` 内部领域模型精准映射为 `src/shared/ipc/types.ts` 契约 DTO（零字段漂移）；
//! - 处理 `agent_rules_draft_close_ack` 关闭前冲刷握手，确保脏草稿绝不先挂起、绝不被 15s 回收销毁。

use super::spawn_blocking_ipc;
use crate::agent_rules::draft::{DraftCloseAckRequest, DraftSyncRequest};
use crate::agent_rules::managed_block::{
    inspect_managed_block_in_slice, EolStyle, ManagedBlockIssue, ManagedBlockReport,
    ManagedBlockStatus, RepairSpan, DEFAULT_PROFILE_ID, UTF8_BOM,
};
use crate::agent_rules::mdc::{MdcMeta, MdcStatus};
use crate::agent_rules::plan_tx::{
    BackupEntryDto, CommitPlanResponse, PlanAction, PreviewPlanResponse, RecoverAction,
    RecoverTxResponse, TxItemState, TxLog, TxStatus,
};
use crate::agent_rules::presets_scan::{
    list_presets, PresetActionRequest, PresetActionResponse, PresetDirInfo, PresetMeta,
    WorkspaceScanRequest, WorkspaceScanResult, DEFAULT_READ_PAGE_BYTES,
};
use crate::agent_rules::registry::{
    LoadStatus, RuleFormat, RuleTargetDto, TargetScope, DEFAULT_SOFT_BUDGET_BYTES,
    MAX_RULE_FILE_BYTES,
};
use crate::agent_rules::{
    PreviewPlanRequest, ReadTargetResponse, RegisterCustomTargetRequest,
};
use crate::crypto_util::sha256_hex;
use crate::events::EVENT_DASHBOARD_RULES_NAV;
use crate::security::window_origin::{verify_app_command_window, verify_main_only_window};
use crate::state::AppRuntimeState;
use crate::windows::{
    hide_and_schedule_dashboard_reclaim, hide_dashboard_preserving_draft, show_or_create_window_bg,
};
use crate::AppError;
use axon_core::ipc_error::FusionErrorCode;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tauri::{AppHandle, Emitter, State, WebviewWindow};

// ── 窗口与来源校验 ──

fn verify_dash_rules_window(window: &WebviewWindow) -> Result<(), AppError> {
    verify_app_command_window(
        window,
        false,
        "规则中心仅允许独立仪表板窗口（dashboard）调用",
        FusionErrorCode::Denied,
    )
    .map_err(|e| AppError::Security(e.message))
}

fn verify_main_rules_nav_window(window: &WebviewWindow) -> Result<(), AppError> {
    verify_main_only_window(
        window,
        "定向打开规则中心仅允许主控制面板（main）调用",
        FusionErrorCode::Denied,
    )
    .map_err(|e| AppError::Security(e.message))
}

fn active_workspace_root(state: &AppRuntimeState) -> Option<PathBuf> {
    Some(
        state
            .active_workspace()
            .path_guard
            .canonical_root()
            .to_path_buf(),
    )
}

// ── 前端契约 DTO（严格对齐 src/shared/ipc/types.ts §3.1 / §3.2） ──

#[derive(Debug, Clone, Serialize)]
pub struct DashboardRulesNavHintResp {
    pub instance_id: Option<String>,
    pub target_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_target_id: Option<String>,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRuleMdcMetaResp {
    pub raw_frontmatter: String,
    pub description: Option<String>,
    pub globs: Option<Vec<String>>,
    pub always_apply: Option<bool>,
    pub unknown_keys: Vec<String>,
    pub static_verdict: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRuleTargetResp {
    pub target_id: String,
    pub agent_id: String,
    pub agent_label: String,
    pub scope: &'static str,
    pub label: String,
    pub path: String,
    pub exists: bool,
    pub byte_len: usize,
    pub char_count: usize,
    pub sha256: Option<String>,
    pub format: &'static str,
    pub soft_budget_bytes: usize,
    pub priority_note: Option<String>,
    pub instance_id: Option<String>,
    pub instance_display_index: Option<u32>,
    pub load_status: &'static str,
    pub load_notes: Vec<String>,
    pub managed_block_status: &'static str,
    pub synced_with_draft: bool,
    pub is_custom: bool,
    pub writable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRulePresetDirResp {
    pub dir_id: String,
    pub path: String,
    pub label: String,
    pub builtin: bool,
    pub file_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRulePresetMetaResp {
    pub preset_id: String,
    pub name: String,
    pub path: String,
    pub dir_id: String,
    pub byte_len: usize,
    pub updated_at_ms: u64,
    pub format: &'static str,
    pub excerpt: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRuleDraftSessionResp {
    pub session_id: String,
    pub target_key: String,
    pub version: u64,
    pub content: String,
    pub dirty: bool,
    pub persist_enabled: bool,
    pub updated_at_ms: u64,
    pub base_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRulePendingTxResp {
    pub tx_id: String,
    pub created_at_ms: u64,
    pub action: &'static str,
    pub total_targets: usize,
    pub committed_count: usize,
    pub failed_count: usize,
    pub summary: String,
    pub recoverable_targets: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRulesStateResp {
    pub targets: Vec<AgentRuleTargetResp>,
    pub preset_dirs: Vec<AgentRulePresetDirResp>,
    pub presets: Vec<AgentRulePresetMetaResp>,
    pub draft: Option<AgentRuleDraftSessionResp>,
    pub draft_persist_enabled: bool,
    pub pending_transactions: Vec<AgentRulePendingTxResp>,
    pub max_file_bytes: usize,
    pub budget_note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRuleReadTargetResp {
    pub target_id: String,
    pub path: String,
    pub exists: bool,
    pub content: String,
    pub sha256: Option<String>,
    pub byte_len: usize,
    pub char_count: usize,
    pub eol_style: &'static str,
    pub has_bom: bool,
    pub has_trailing_newline: bool,
    pub managed_block_status: &'static str,
    pub managed_block_profile: Option<String>,
    pub managed_block_sha256: Option<String>,
    pub mdc_meta: Option<AgentRuleMdcMetaResp>,
    pub load_status: &'static str,
    pub load_notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRuleConflictInfoResp {
    pub target_id: String,
    pub reason: String,
    pub baseline_text: Option<String>,
    pub disk_text: String,
    pub draft_text: String,
    pub can_manual_repair: bool,
    pub suggested_span: Option<RepairSpan>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRulePlanTargetPreviewResp {
    pub target_id: String,
    pub label: String,
    pub path: String,
    pub physical_key: String,
    pub deduped_aliases: Vec<String>,
    pub existed: bool,
    pub original_sha256: Option<String>,
    pub final_sha256: String,
    pub final_byte_len: usize,
    pub soft_budget_bytes: usize,
    pub over_budget: bool,
    pub unified_diff: String,
    pub conflict: Option<AgentRuleConflictInfoResp>,
    pub warnings: Vec<String>,
    pub blocked_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRulePreviewPlanResp {
    pub plan_id: String,
    pub action: String,
    pub expires_at_ms: u64,
    pub targets: Vec<AgentRulePlanTargetPreviewResp>,
    pub has_conflicts: bool,
    pub can_commit: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRuleCommitTargetResultResp {
    pub target_id: String,
    pub label: String,
    pub path: String,
    pub status: &'static str,
    pub backup_id: Option<String>,
    pub new_sha256: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRuleCommitResultResp {
    pub tx_id: String,
    pub plan_id: String,
    pub overall: &'static str,
    pub results: Vec<AgentRuleCommitTargetResultResp>,
    pub recoverable: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRuleRecoverTxResultResp {
    pub tx_id: String,
    pub action: &'static str,
    pub restored_count: usize,
    pub skipped_external_mod: Vec<String>,
    pub errors: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRuleBackupItemResp {
    pub backup_id: String,
    pub target_id: String,
    pub created_at_ms: u64,
    pub sha256: String,
    pub byte_len: usize,
    pub protected_by_tx: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRulePresetActionResp {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dirs: Option<Vec<AgentRulePresetDirResp>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presets: Option<Vec<AgentRulePresetMetaResp>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<AgentRulePresetMetaResp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_pages: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_more: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRuleScanHitResp {
    pub path: String,
    pub agent_hint: String,
    pub format: &'static str,
    pub byte_len: usize,
    pub already_registered: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRuleScanWorkspaceResultResp {
    pub scan_id: String,
    pub hits: Vec<AgentRuleScanHitResp>,
    pub truncated: bool,
    pub cancelled: bool,
    pub timed_out: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRuleDraftSyncAckResp {
    pub session_id: String,
    pub ack_version: u64,
    pub accepted: bool,
    pub persisted: bool,
    pub stale_ignored: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRuleDraftCloseAckResp {
    pub ok: bool,
    pub hidden: bool,
}

// ── 映射辅助函数 ──

fn map_scope(s: TargetScope) -> &'static str {
    match s {
        TargetScope::Global => "global",
        TargetScope::Workspace => "workspace",
        TargetScope::Instance => "instance",
        TargetScope::Custom => "custom",
    }
}

fn map_format(f: RuleFormat) -> &'static str {
    match f {
        RuleFormat::Markdown => "markdown",
        RuleFormat::PlainText => "plain",
        RuleFormat::Mdc => "mdc",
    }
}

fn parse_format_hint(raw: Option<&str>) -> Option<RuleFormat> {
    match raw?.trim().to_ascii_lowercase().as_str() {
        "markdown" | "md" => Some(RuleFormat::Markdown),
        "plain" | "plain_text" | "txt" => Some(RuleFormat::PlainText),
        "mdc" => Some(RuleFormat::Mdc),
        _ => None,
    }
}

fn map_load_status(s: LoadStatus, exists: bool) -> &'static str {
    match s {
        LoadStatus::Written => "written",
        LoadStatus::ExpectedLoad => "expected_load",
        LoadStatus::PossiblyShadowed => "possibly_shadowed",
        LoadStatus::UnverifiedRuntime => {
            if exists {
                "unverified"
            } else {
                "missing"
            }
        }
    }
}

fn map_eol_style(e: EolStyle) -> &'static str {
    match e {
        EolStyle::Lf => "lf",
        EolStyle::Crlf => "crlf",
        EolStyle::Mixed => "mixed",
        EolStyle::None => "none",
    }
}

fn map_managed_block_status(rep: &ManagedBlockReport) -> &'static str {
    match rep.status {
        ManagedBlockStatus::Absent => "none",
        ManagedBlockStatus::Valid => "clean",
        ManagedBlockStatus::Drifted => "drifted",
        ManagedBlockStatus::Corrupted => match rep.issue {
            Some(ManagedBlockIssue::MissingEnd) => "missing_end",
            Some(ManagedBlockIssue::MissingBegin) => "missing_begin",
            Some(ManagedBlockIssue::NestedBlock) => "nested",
            _ => "corrupted",
        },
    }
}

fn map_plan_action_to_fe(action: PlanAction) -> &'static str {
    match action {
        PlanAction::SyncManagedBlock => "sync_managed",
        PlanAction::WithdrawManagedBlock => "withdraw_managed",
        PlanAction::FullMirror => "sync_mirror",
        PlanAction::RestoreBackup => "restore_backup",
        PlanAction::ConvertToMdc => "sync_mirror",
    }
}

fn parse_fe_plan_action(raw: &str) -> Result<(PlanAction, String), AppError> {
    let clean = raw.trim().to_ascii_lowercase();
    match clean.as_str() {
        "sync_managed" | "sync_managed_block" => {
            Ok((PlanAction::SyncManagedBlock, "sync_managed".into()))
        }
        "repair_managed" => Ok((PlanAction::SyncManagedBlock, "repair_managed".into())),
        "sync_mirror" | "full_mirror" => Ok((PlanAction::FullMirror, "sync_mirror".into())),
        "withdraw_managed" | "withdraw_managed_block" => {
            Ok((PlanAction::WithdrawManagedBlock, "withdraw_managed".into()))
        }
        "convert_to_mdc" => Ok((PlanAction::ConvertToMdc, "sync_mirror".into())),
        other => Err(AppError::Config(format!("未知的规则计划操作: {}", other))),
    }
}

fn dir_id_for_info(info: &PresetDirInfo) -> String {
    if info.is_default {
        "default".to_string()
    } else {
        format!("dir:{}", &sha256_hex(info.path.as_bytes())[..12])
    }
}

fn dir_label_for_info(info: &PresetDirInfo) -> String {
    if info.is_default {
        "默认提示词库".to_string()
    } else {
        Path::new(&info.path)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&info.path)
            .to_string()
    }
}

fn map_preset_dirs_and_metas(
    dirs: &[PresetDirInfo],
    presets: &[PresetMeta],
) -> (Vec<AgentRulePresetDirResp>, Vec<AgentRulePresetMetaResp>) {
    let mut path_to_dir_id: HashMap<&str, String> = HashMap::new();
    let mut count_by_dir: HashMap<String, usize> = HashMap::new();
    for d in dirs {
        let did = dir_id_for_info(d);
        path_to_dir_id.insert(d.path.as_str(), did);
    }

    let mapped_presets: Vec<AgentRulePresetMetaResp> = presets
        .iter()
        .map(|p| {
            let did = path_to_dir_id
                .get(p.dir_path.as_str())
                .cloned()
                .unwrap_or_else(|| {
                    if p.is_default_dir {
                        "default".to_string()
                    } else {
                        format!("dir:{}", &sha256_hex(p.dir_path.as_bytes())[..12])
                    }
                });
            *count_by_dir.entry(did.clone()).or_insert(0) += 1;
            AgentRulePresetMetaResp {
                preset_id: p.preset_id.clone(),
                name: p.name.clone(),
                path: p.path.clone(),
                dir_id: did,
                byte_len: p.byte_len,
                updated_at_ms: p.modified_ms,
                format: map_format(p.format),
                excerpt: None,
            }
        })
        .collect();

    let mapped_dirs: Vec<AgentRulePresetDirResp> = dirs
        .iter()
        .map(|d| {
            let did = dir_id_for_info(d);
            let file_count = count_by_dir.get(&did).copied().unwrap_or(0);
            AgentRulePresetDirResp {
                dir_id: did,
                path: d.path.clone(),
                label: dir_label_for_info(d),
                builtin: d.is_default,
                file_count,
            }
        })
        .collect();

    (mapped_dirs, mapped_presets)
}

fn map_target_dto(t: RuleTargetDto) -> AgentRuleTargetResp {
    let mut sha256 = None;
    let mut char_count = 0usize;
    let mut managed_status = "none";

    if t.exists && t.byte_len <= MAX_RULE_FILE_BYTES {
        if let Ok(raw) = fs::read(&t.path) {
            sha256 = Some(sha256_hex(&raw));
            let text_slice = raw.strip_prefix(UTF8_BOM).unwrap_or(&raw);
            if let Ok(s) = std::str::from_utf8(text_slice) {
                char_count = s.chars().count();
            }
            if let Ok(mb) = inspect_managed_block_in_slice(&raw, 0, DEFAULT_PROFILE_ID) {
                managed_status = map_managed_block_status(&mb);
            }
        }
    }

    let priority_note = Some(format!("优先级 #{}", t.priority));
    AgentRuleTargetResp {
        target_id: t.target_id,
        agent_id: t.client_id,
        agent_label: t.client_name,
        scope: map_scope(t.scope),
        label: t.label,
        path: t.path,
        exists: t.exists,
        byte_len: t.byte_len,
        char_count,
        sha256,
        format: map_format(t.format),
        soft_budget_bytes: t.soft_budget_bytes,
        priority_note,
        instance_id: t.instance_id,
        instance_display_index: t.display_index,
        load_status: map_load_status(t.load_status, t.exists),
        load_notes: t.load_notes,
        managed_block_status: managed_status,
        synced_with_draft: false,
        is_custom: t.is_custom,
        writable: true,
    }
}

fn map_pending_tx(tx: TxLog) -> AgentRulePendingTxResp {
    let total_targets = tx.items.len();
    let committed_count = tx
        .items
        .iter()
        .filter(|i| i.state == TxItemState::Committed)
        .count();
    let failed_count = tx
        .items
        .iter()
        .filter(|i| i.state == TxItemState::Failed)
        .count();
    let recoverable_targets: Vec<String> = tx
        .items
        .iter()
        .filter(|i| i.state == TxItemState::Committed)
        .flat_map(|i| i.target_ids.iter().cloned())
        .collect();
    let summary = format!(
        "已写入 {}/{} 项（失败 {} 项），可安全回滚未外改文件",
        committed_count, total_targets, failed_count
    );
    AgentRulePendingTxResp {
        tx_id: tx.tx_id,
        created_at_ms: tx.created_at_ms,
        action: map_plan_action_to_fe(tx.action),
        total_targets,
        committed_count,
        failed_count,
        summary,
        recoverable_targets,
    }
}

fn map_mdc_meta(m: MdcMeta, content: &str) -> AgentRuleMdcMetaResp {
    let raw_frontmatter = if m.has_frontmatter
        && m.frontmatter_byte_len <= content.len()
        && content.is_char_boundary(m.frontmatter_byte_len)
    {
        content[..m.frontmatter_byte_len].to_string()
    } else {
        String::new()
    };
    let static_verdict = match m.status {
        MdcStatus::Unanalyzable => "unverifiable".to_string(),
        MdcStatus::Valid | MdcStatus::NoFrontmatter => "ok".to_string(),
    };
    let globs = (!m.globs.is_empty()).then_some(m.globs);
    let notes: Vec<String> = m.reason.into_iter().collect();
    AgentRuleMdcMetaResp {
        raw_frontmatter,
        description: m.description,
        globs,
        always_apply: m.always_apply,
        unknown_keys: m.unknown_keys,
        static_verdict,
        notes,
    }
}

fn map_read_target_response(r: ReadTargetResponse) -> AgentRuleReadTargetResp {
    let managed_block_status = map_managed_block_status(&r.managed_block);
    let managed_block_profile = r.managed_block.block.as_ref().map(|b| b.id.clone());
    let managed_block_sha256 = r
        .managed_block
        .block
        .as_ref()
        .map(|b| b.actual_body_sha256.clone());
    let mdc_meta = r.mdc_meta.map(|m| map_mdc_meta(m, &r.content));
    AgentRuleReadTargetResp {
        target_id: r.target_id,
        path: r.path,
        exists: r.exists,
        content: r.content,
        sha256: r.exists.then_some(r.sha256),
        byte_len: r.byte_len,
        char_count: r.char_count,
        eol_style: map_eol_style(r.eol_style),
        has_bom: r.has_bom,
        has_trailing_newline: r.has_trailing_newline,
        managed_block_status,
        managed_block_profile,
        managed_block_sha256,
        mdc_meta,
        load_status: map_load_status(r.load_status, r.exists),
        load_notes: r.load_notes,
    }
}

fn map_preview_plan_response(
    resp: PreviewPlanResponse,
    fe_action: String,
    target_meta: &HashMap<String, (String, usize)>,
) -> AgentRulePreviewPlanResp {
    let mut has_conflicts = false;
    let mut top_warnings: Vec<String> = Vec::new();
    let targets: Vec<AgentRulePlanTargetPreviewResp> = resp
        .items
        .into_iter()
        .map(|item| {
            let primary_id = item
                .target_ids
                .first()
                .cloned()
                .unwrap_or_else(|| item.physical_key.clone());
            let deduped_aliases = if item.target_ids.len() > 1 {
                item.target_ids[1..].to_vec()
            } else {
                Vec::new()
            };
            let (label, soft_budget_bytes) = target_meta
                .get(&primary_id)
                .cloned()
                .unwrap_or_else(|| {
                    let fallback_label = Path::new(&item.canonical_path)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("rule")
                        .to_string();
                    (fallback_label, DEFAULT_SOFT_BUDGET_BYTES)
                });
            let mut warnings = Vec::new();
            if item.soft_budget_exceeded {
                let w = format!(
                    "内容长度 ({} B) 超出推荐软预算 ({} B)",
                    item.final_byte_len, soft_budget_bytes
                );
                warnings.push(w.clone());
                top_warnings.push(format!("{}: {}", label, w));
            }
            if !deduped_aliases.is_empty() {
                warnings.push(format!(
                    "已按物理路径去重，合并 {} 个同文件别名仅写入一次",
                    deduped_aliases.len()
                ));
            }
            let conflict = item.conflict.map(|c| {
                has_conflicts = true;
                AgentRuleConflictInfoResp {
                    target_id: primary_id.clone(),
                    reason: c.detail,
                    baseline_text: c.baseline,
                    disk_text: c.disk,
                    draft_text: c.draft,
                    can_manual_repair: true,
                    suggested_span: c.suggested_span,
                }
            });
            AgentRulePlanTargetPreviewResp {
                target_id: primary_id,
                label,
                path: item.canonical_path,
                physical_key: item.physical_key,
                deduped_aliases,
                existed: item.expected_existed,
                original_sha256: item.expected_original_sha256,
                final_sha256: item.final_sha256,
                final_byte_len: item.final_byte_len,
                soft_budget_bytes,
                over_budget: item.soft_budget_exceeded,
                unified_diff: item.unified_diff,
                conflict,
                warnings,
                blocked_reason: item.blocking_error,
            }
        })
        .collect();

    AgentRulePreviewPlanResp {
        plan_id: resp.plan_id,
        action: fe_action,
        expires_at_ms: resp.expires_at_secs.saturating_mul(1000),
        targets,
        has_conflicts,
        can_commit: !resp.has_blocking_issues,
        warnings: top_warnings,
    }
}

fn map_commit_plan_response(resp: CommitPlanResponse) -> AgentRuleCommitResultResp {
    let overall = match resp.status {
        TxStatus::Committed => "ok",
        TxStatus::PartialFailure => "partial",
        _ => "failed",
    };
    let results: Vec<AgentRuleCommitTargetResultResp> = resp
        .items
        .into_iter()
        .map(|item| {
            let target_id = item
                .target_ids
                .first()
                .cloned()
                .unwrap_or_else(|| item.physical_key.clone());
            let label = Path::new(&item.canonical_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("rule")
                .to_string();
            let status = match item.state {
                TxItemState::Committed => "committed",
                TxItemState::Pending | TxItemState::BackedUp => "skipped",
                TxItemState::Failed => {
                    if item
                        .error
                        .as_deref()
                        .is_some_and(|e| e.contains("SHA-256") || e.contains("modified"))
                    {
                        "conflict"
                    } else {
                        "failed"
                    }
                }
                TxItemState::RolledBack | TxItemState::RollbackSkippedExternalModified => "failed",
            };
            let new_sha256 = (item.state == TxItemState::Committed).then_some(item.written_sha256);
            AgentRuleCommitTargetResultResp {
                target_id,
                label,
                path: item.canonical_path,
                status,
                backup_id: item.backup_id,
                new_sha256,
                error: item.error,
            }
        })
        .collect();

    let recoverable =
        resp.partial_success || (resp.committed_count > 0 && resp.failed_count > 0);
    let message = match overall {
        "ok" => format!("已安全写入并读回校验 {} 个目标文件", resp.committed_count),
        "partial" => format!(
            "部分目标写入成功（成功 {} / 失败 {}），可一键安全回滚已提交项",
            resp.committed_count, resp.failed_count
        ),
        _ => format!("写入未完成（失败 {} 项）", resp.failed_count),
    };

    AgentRuleCommitResultResp {
        tx_id: resp.tx_id,
        plan_id: resp.plan_id,
        overall,
        results,
        recoverable,
        message,
    }
}

fn map_recover_tx_response(
    resp: RecoverTxResponse,
    action: RecoverAction,
) -> AgentRuleRecoverTxResultResp {
    let action_str = match action {
        RecoverAction::RollbackSafe => "rollback_safe",
        RecoverAction::Dismiss => "dismiss",
    };
    let mut skipped_external_mod = Vec::new();
    let mut errors = Vec::new();
    for item in &resp.items {
        if item.state == TxItemState::RollbackSkippedExternalModified {
            skipped_external_mod.push(item.canonical_path.clone());
        } else if let Some(ref e) = item.error {
            if item.state == TxItemState::Failed {
                errors.push(format!("{}: {}", item.canonical_path, e));
            }
        }
    }
    let message = match action {
        RecoverAction::RollbackSafe => {
            if skipped_external_mod.is_empty() {
                format!("已安全回滚 {} 个文件", resp.rolled_back_count)
            } else {
                format!(
                    "已安全回滚 {} 个文件；跳过 {} 个已被外部修改的文件",
                    resp.rolled_back_count,
                    skipped_external_mod.len()
                )
            }
        }
        RecoverAction::Dismiss => "已忽略未结事务提醒（保留历史快照）".to_string(),
    };
    AgentRuleRecoverTxResultResp {
        tx_id: resp.tx_id,
        action: action_str,
        restored_count: resp.rolled_back_count,
        skipped_external_mod,
        errors,
        message,
    }
}

fn infer_agent_hint_from_filename(file_name: &str, path: &str) -> String {
    let lower = file_name.to_ascii_lowercase();
    let lower_path = path.to_ascii_lowercase();
    if lower.contains("claude") {
        "claude-code".into()
    } else if lower == "agents.override.md" || lower == "agents.md" {
        if lower_path.contains(".zcode") {
            "zcode".into()
        } else if lower_path.contains("opencode") {
            "opencode".into()
        } else {
            "codex".into()
        }
    } else if lower.contains("gemini") {
        "gemini-cli".into()
    } else if lower.ends_with(".mdc") || lower.contains("cursor") {
        "cursor".into()
    } else if lower.contains("windsurf") {
        "windsurf".into()
    } else if lower.contains("cline") {
        "cline".into()
    } else if lower.contains("roo") {
        "roo".into()
    } else if lower.contains("kilo") {
        "kilo".into()
    } else if lower.contains("copilot") {
        "copilot".into()
    } else if lower.contains("trae") {
        "trae".into()
    } else if lower.contains("aider") {
        "aider".into()
    } else {
        "custom".into()
    }
}

// ── 17 个规则中心 IPC 命令实现 ──

/// 1) `open_dashboard_rules`（`MainOnly` + 随包来源校验）：
/// 去重写入 30s 一次性导航令牌，打开/聚焦 `dashboard` 并仅向 `"dashboard"` 定向发 `dashboard://rules-nav`（绝不触发写入）。
pub fn open_dashboard_rules(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<AppRuntimeState>>,
    instance_id: Option<String>,
    target_id: Option<String>,
) -> Result<(), AppError> {
    verify_main_rules_nav_window(&window)?;
    let hint = state
        .agent_rules
        .set_dashboard_rules_nav(instance_id, target_id);
    let payload = DashboardRulesNavHintResp {
        instance_id: hint.instance_id,
        target_id: hint.target_id,
        resolved_target_id: None,
        expires_at_ms: hint.expires_at_secs.saturating_mul(1000),
    };
    let after_ready: Box<dyn FnOnce(&AppHandle) + Send> = Box::new(move |app_ready| {
        let _ = app_ready.emit_to("dashboard", EVENT_DASHBOARD_RULES_NAV, payload);
    });
    show_or_create_window_bg(app, "dashboard", false, Some(after_ready));
    Ok(())
}

/// 2) `consume_dashboard_rules_nav`（`DashOnly` + 随包来源校验）：
/// 领取并销毁一次性导航令牌，后端按当前同步后的目标重新解析目标与归属。
pub fn consume_dashboard_rules_nav(
    window: WebviewWindow,
    state: State<'_, Arc<AppRuntimeState>>,
) -> Result<Option<DashboardRulesNavHintResp>, AppError> {
    verify_dash_rules_window(&window)?;
    let Some(hint) = state.agent_rules.consume_dashboard_rules_nav() else {
        return Ok(None);
    };
    state.sync_agent_rules_instance_mounts();
    let ws_root = active_workspace_root(state.inner());
    let st_dto = state.agent_rules.get_state(ws_root.as_deref());

    let resolved_target_id = if let Some(ref tid) = hint.target_id {
        st_dto
            .targets
            .iter()
            .find(|t| &t.target_id == tid)
            .map(|t| t.target_id.clone())
    } else if let Some(ref iid) = hint.instance_id {
        st_dto
            .targets
            .iter()
            .find(|t| t.instance_id.as_deref() == Some(iid.as_str()))
            .map(|t| t.target_id.clone())
    } else {
        None
    };

    Ok(Some(DashboardRulesNavHintResp {
        instance_id: hint.instance_id,
        target_id: hint.target_id,
        resolved_target_id,
        expires_at_ms: hint.expires_at_secs.saturating_mul(1000),
    }))
}

/// 3) `agent_rules_get_state`（`DashOnly`）
pub async fn agent_rules_get_state(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
) -> Result<AgentRulesStateResp, AppError> {
    verify_dash_rules_window(&window)?;
    spawn_blocking_ipc(move || {
        state.sync_agent_rules_instance_mounts();
        let ws_root = active_workspace_root(&state);
        let raw = state.agent_rules.get_state(ws_root.as_deref());
        let (preset_dirs, presets) = map_preset_dirs_and_metas(&raw.preset_dirs, &raw.presets);
        let targets: Vec<AgentRuleTargetResp> =
            raw.targets.into_iter().map(map_target_dto).collect();
        let draft = raw.drafts.into_iter().next().map(|d| AgentRuleDraftSessionResp {
            session_id: d.session_id,
            target_key: d.target_key,
            version: d.version,
            content: d.content,
            dirty: d.dirty,
            persist_enabled: raw.draft_persist_enabled,
            updated_at_ms: d.updated_at_ms,
            base_sha256: None,
        });
        let pending_transactions: Vec<AgentRulePendingTxResp> = raw
            .open_transactions
            .into_iter()
            .map(map_pending_tx)
            .collect();
        let budget_note = (!raw.soft_budget_notes.is_empty()).then(|| {
            raw.soft_budget_notes
                .iter()
                .map(|n| n.note.as_str())
                .collect::<Vec<_>>()
                .join("；")
        });
        Ok(AgentRulesStateResp {
            targets,
            preset_dirs,
            presets,
            draft,
            draft_persist_enabled: raw.draft_persist_enabled,
            pending_transactions,
            max_file_bytes: raw.max_file_bytes,
            budget_note,
        })
    })
    .await
}

/// 4) `agent_rules_read_target`（`DashOnly`）
pub async fn agent_rules_read_target(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    target_id: String,
) -> Result<AgentRuleReadTargetResp, AppError> {
    verify_dash_rules_window(&window)?;
    spawn_blocking_ipc(move || {
        state.sync_agent_rules_instance_mounts();
        let ws_root = active_workspace_root(&state);
        let res = state
            .agent_rules
            .read_target(&target_id, ws_root.as_deref())?;
        Ok(map_read_target_response(res))
    })
    .await
}

/// 5) `agent_rules_register_custom_target`（`DashOnly`）
pub async fn agent_rules_register_custom_target(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    path: String,
    label: Option<String>,
    format_hint: Option<String>,
) -> Result<AgentRuleTargetResp, AppError> {
    verify_dash_rules_window(&window)?;
    spawn_blocking_ipc(move || {
        state.sync_agent_rules_instance_mounts();
        let ws_root = active_workspace_root(&state);
        let target = state.agent_rules.register_custom_target(
            RegisterCustomTargetRequest {
                path,
                label,
                format_hint: parse_format_hint(format_hint.as_deref()),
            },
            ws_root.as_deref(),
        )?;
        Ok(map_target_dto(target))
    })
    .await
}

/// 6) `agent_rules_remove_custom_target`（`DashOnly`）
pub fn agent_rules_remove_custom_target(
    window: WebviewWindow,
    state: State<'_, Arc<AppRuntimeState>>,
    target_id: String,
) -> Result<bool, AppError> {
    verify_dash_rules_window(&window)?;
    state.agent_rules.remove_custom_target(&target_id)
}

/// 7) `agent_rules_preview_plan`（`DashOnly`）
pub async fn agent_rules_preview_plan(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    action: String,
    target_ids: Vec<String>,
    draft_content: String,
    profile_id: Option<String>,
    repair_span: Option<RepairSpan>,
) -> Result<AgentRulePreviewPlanResp, AppError> {
    verify_dash_rules_window(&window)?;
    let win_label = window.label().to_string();
    spawn_blocking_ipc(move || {
        state.sync_agent_rules_instance_mounts();
        let ws_root = active_workspace_root(&state);
        let (plan_action, fe_action) = parse_fe_plan_action(&action)?;
        let st_dto = state.agent_rules.get_state(ws_root.as_deref());
        let meta_map: HashMap<String, (String, usize)> = st_dto
            .targets
            .into_iter()
            .map(|t| (t.target_id, (t.label, t.soft_budget_bytes)))
            .collect();
        let resp = state.agent_rules.preview_plan(
            PreviewPlanRequest {
                action: plan_action,
                target_ids,
                draft_content,
                profile_id,
                repair_span,
                mdc_description: None,
                mdc_globs: None,
                mdc_always_apply: None,
            },
            &win_label,
            ws_root.as_deref(),
        )?;
        Ok(map_preview_plan_response(resp, fe_action, &meta_map))
    })
    .await
}

/// 8) `agent_rules_commit_plan`（`DashOnly`，严禁接收可变正文）
pub async fn agent_rules_commit_plan(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    plan_id: String,
) -> Result<AgentRuleCommitResultResp, AppError> {
    verify_dash_rules_window(&window)?;
    let win_label = window.label().to_string();
    spawn_blocking_ipc(move || {
        let res = state.agent_rules.commit_plan(&plan_id, &win_label)?;
        Ok(map_commit_plan_response(res))
    })
    .await
}

/// 9) `agent_rules_recover_transaction`（`DashOnly`）
pub async fn agent_rules_recover_transaction(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    tx_id: String,
    action: String,
) -> Result<AgentRuleRecoverTxResultResp, AppError> {
    verify_dash_rules_window(&window)?;
    spawn_blocking_ipc(move || {
        let rec_action = match action.trim().to_ascii_lowercase().as_str() {
            "rollback_safe" => RecoverAction::RollbackSafe,
            "dismiss" => RecoverAction::Dismiss,
            other => {
                return Err(AppError::Config(format!(
                    "未知的事务恢复操作: {}",
                    other
                )));
            }
        };
        let res = state.agent_rules.recover_transaction(&tx_id, rec_action)?;
        Ok(map_recover_tx_response(res, rec_action))
    })
    .await
}

/// 10) `agent_rules_list_backups`（`DashOnly`）
pub async fn agent_rules_list_backups(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    target_id: String,
) -> Result<Vec<AgentRuleBackupItemResp>, AppError> {
    verify_dash_rules_window(&window)?;
    spawn_blocking_ipc(move || {
        state.sync_agent_rules_instance_mounts();
        let ws_root = active_workspace_root(&state);
        let list: Vec<BackupEntryDto> = state
            .agent_rules
            .list_backups(&target_id, ws_root.as_deref())?;
        Ok(list
            .into_iter()
            .map(|b| AgentRuleBackupItemResp {
                backup_id: b.backup_id,
                target_id: target_id.clone(),
                created_at_ms: b.created_at_secs.saturating_mul(1000),
                sha256: b.sha256,
                byte_len: b.byte_len,
                protected_by_tx: b.protected_by_open_tx,
                reason: None,
            })
            .collect())
    })
    .await
}

/// 11) `agent_rules_preview_restore`（`DashOnly`）
pub async fn agent_rules_preview_restore(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    target_id: String,
    backup_id: String,
) -> Result<AgentRulePreviewPlanResp, AppError> {
    verify_dash_rules_window(&window)?;
    let win_label = window.label().to_string();
    spawn_blocking_ipc(move || {
        state.sync_agent_rules_instance_mounts();
        let ws_root = active_workspace_root(&state);
        let st_dto = state.agent_rules.get_state(ws_root.as_deref());
        let meta_map: HashMap<String, (String, usize)> = st_dto
            .targets
            .into_iter()
            .map(|t| (t.target_id, (t.label, t.soft_budget_bytes)))
            .collect();
        let resp = state.agent_rules.preview_restore(
            &target_id,
            &backup_id,
            &win_label,
            ws_root.as_deref(),
        )?;
        Ok(map_preview_plan_response(
            resp,
            "restore_backup".into(),
            &meta_map,
        ))
    })
    .await
}

/// 12) `agent_rules_preset_action`（`DashOnly`）
#[allow(clippy::too_many_arguments)]
pub async fn agent_rules_preset_action(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    action: String,
    dir_path: Option<String>,
    dir_id: Option<String>,
    file_path: Option<String>,
    preset_id: Option<String>,
    name: Option<String>,
    content: Option<String>,
    page: Option<usize>,
    page_size: Option<usize>,
) -> Result<AgentRulePresetActionResp, AppError> {
    verify_dash_rules_window(&window)?;
    spawn_blocking_ipc(move || {
        let req_page = page.unwrap_or(1).max(1);
        let req_page_size = page_size
            .unwrap_or(DEFAULT_READ_PAGE_BYTES)
            .clamp(512, MAX_RULE_FILE_BYTES);

        let resolve_dir_from_id = |target_dir_id: Option<&str>| -> Option<String> {
            let tid = target_dir_id?.trim();
            if tid.is_empty() {
                return None;
            }
            let (cur_dirs, _) = list_presets(state.agent_rules.data_dir());
            cur_dirs
                .into_iter()
                .find(|d| dir_id_for_info(d) == tid)
                .map(|d| d.path)
        };

        let domain_req = match action.trim().to_ascii_lowercase().as_str() {
            "list" => PresetActionRequest::List,
            "add_dir" => {
                let p = dir_path
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| AppError::Config("缺少预设目录路径 dir_path".into()))?;
                PresetActionRequest::AddDir { dir_path: p }
            }
            "remove_dir" => {
                let p = dir_path
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| resolve_dir_from_id(dir_id.as_deref()))
                    .ok_or_else(|| AppError::Config("未找到要移除的预设目录".into()))?;
                PresetActionRequest::RemoveDir { dir_path: p }
            }
            "import_file" => {
                let src = file_path
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| AppError::Config("缺少导入文件路径 file_path".into()))?;
                PresetActionRequest::ImportFile {
                    source_path: src,
                    target_name: name,
                    overwrite: Some(false),
                }
            }
            "read_page" => {
                let pid = preset_id
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| AppError::Config("缺少预设 ID preset_id".into()))?;
                let offset_bytes = req_page.saturating_sub(1).saturating_mul(req_page_size);
                PresetActionRequest::ReadPage {
                    preset_id: pid,
                    offset_bytes: Some(offset_bytes),
                    limit_bytes: Some(req_page_size),
                }
            }
            "save_as" => {
                let fname = name
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| AppError::Config("缺少预设文件名 name".into()))?;
                let body = content.unwrap_or_default();
                let resolved_dir = dir_path
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| resolve_dir_from_id(dir_id.as_deref()));
                PresetActionRequest::SaveAs {
                    file_name: fname,
                    content: body,
                    dir_path: resolved_dir,
                    overwrite: Some(true),
                }
            }
            "delete" => {
                let pid = preset_id
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| AppError::Config("缺少要删除的预设 ID preset_id".into()))?;
                PresetActionRequest::Delete { preset_id: pid }
            }
            other => {
                return Err(AppError::Config(format!("未知的预设操作: {}", other)));
            }
        };

        let raw: PresetActionResponse = state.agent_rules.preset_action(domain_req)?;
        let (dirs, presets) = map_preset_dirs_and_metas(&raw.dirs, &raw.presets);
        let preset = raw.item.map(|it| {
            presets
                .iter()
                .find(|p| p.preset_id == it.preset_id)
                .cloned()
                .unwrap_or_else(|| AgentRulePresetMetaResp {
                    preset_id: it.preset_id,
                    name: it.name,
                    path: it.path,
                    dir_id: if it.is_default_dir {
                        "default".into()
                    } else {
                        format!("dir:{}", &sha256_hex(it.dir_path.as_bytes())[..12])
                    },
                    byte_len: it.byte_len,
                    updated_at_ms: it.modified_ms,
                    format: map_format(it.format),
                    excerpt: None,
                })
        });

        let (page_content, out_page, total_pages, has_more) = if let Some(pg) = raw.page {
            let tot_pages = if pg.total_bytes == 0 {
                1
            } else {
                pg.total_bytes.div_ceil(req_page_size).max(1)
            };
            (
                Some(pg.content_chunk),
                Some(req_page),
                Some(tot_pages),
                Some(pg.has_more),
            )
        } else {
            (None, None, None, None)
        };

        Ok(AgentRulePresetActionResp {
            ok: raw.ok,
            dirs: Some(dirs),
            presets: Some(presets),
            preset,
            page_content,
            page: out_page,
            total_pages,
            has_more,
            message: None,
        })
    })
    .await
}

/// 13) `agent_rules_scan_workspace`（`DashOnly`）
pub async fn agent_rules_scan_workspace(
    window: WebviewWindow,
    state: Arc<AppRuntimeState>,
    roots: Vec<String>,
    max_depth: Option<usize>,
    scan_id: String,
) -> Result<AgentRuleScanWorkspaceResultResp, AppError> {
    verify_dash_rules_window(&window)?;
    spawn_blocking_ipc(move || {
        let started = Instant::now();
        state.sync_agent_rules_instance_mounts();
        let ws_root = active_workspace_root(&state);
        let registered_keys: HashSet<String> = state
            .agent_rules
            .get_state(ws_root.as_deref())
            .targets
            .into_iter()
            .map(|t| t.physical_key)
            .collect();

        let res: WorkspaceScanResult = state.agent_rules.scan_workspace(WorkspaceScanRequest {
            roots,
            max_depth,
            scan_id,
        })?;

        let hits = res
            .items
            .into_iter()
            .map(|it| AgentRuleScanHitResp {
                agent_hint: infer_agent_hint_from_filename(&it.file_name, &it.path),
                already_registered: registered_keys.contains(&it.physical_key),
                path: it.path,
                format: map_format(it.format),
                byte_len: it.byte_len,
            })
            .collect();

        Ok(AgentRuleScanWorkspaceResultResp {
            scan_id: res.scan_id,
            hits,
            truncated: res.truncated_by_limit,
            cancelled: res.cancelled,
            timed_out: res.timed_out,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    })
    .await
}

/// 14) `agent_rules_cancel_scan`（`DashOnly`）
pub fn agent_rules_cancel_scan(
    window: WebviewWindow,
    state: State<'_, Arc<AppRuntimeState>>,
    scan_id: String,
) -> Result<bool, AppError> {
    verify_dash_rules_window(&window)?;
    Ok(state.agent_rules.cancel_scan(&scan_id))
}

/// 15) `agent_rules_draft_sync`（`DashOnly`）
#[allow(clippy::too_many_arguments)]
pub fn agent_rules_draft_sync(
    window: WebviewWindow,
    state: State<'_, Arc<AppRuntimeState>>,
    session_id: String,
    target_key: String,
    version: u64,
    content: String,
    dirty: bool,
    ime_composing: bool,
    persist_enabled: Option<bool>,
) -> Result<AgentRuleDraftSyncAckResp, AppError> {
    verify_dash_rules_window(&window)?;
    if let Ok(mut active) = state.active_rules_session_id.lock() {
        *active = Some(session_id.clone());
    }
    let res = state.agent_rules.draft_sync(DraftSyncRequest {
        session_id: session_id.clone(),
        target_key,
        version,
        content,
        dirty,
        ime_composing,
        persist_enabled,
    })?;
    Ok(AgentRuleDraftSyncAckResp {
        session_id,
        ack_version: res.current_version,
        accepted: res.accepted,
        persisted: res.persist_enabled,
        stale_ignored: res.stale_rejected,
    })
}

/// 16) `agent_rules_draft_close_ack`（`DashOnly`）：
/// 仅当 `allow_hide == true` 且后端版本校验通过后才隐藏窗口；
/// 若草稿仍处于脏保护态，则隐藏时绝不挂起 WebView 且阻断 15s 销毁定时器；
/// 若 `allow_hide == false`（输入法组字中/保存失败/版本陈旧），保持窗口可见绝不隐藏。
pub fn agent_rules_draft_close_ack(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<AppRuntimeState>>,
    close_req_id: String,
    session_id: String,
    ack_version: u64,
    allow_hide: bool,
    reason: Option<String>,
) -> Result<AgentRuleDraftCloseAckResp, AppError> {
    verify_dash_rules_window(&window)?;

    let is_rules_unmounted = reason.as_deref() == Some("rules_not_mounted");
    let ack = state.agent_rules.draft_close_ack(DraftCloseAckRequest {
        close_req_id: close_req_id.clone(),
        session_id,
        ack_version,
        allow_hide,
        reason,
    });

    // 若本次关闭时规则页签尚未挂载（例如上次残留跨进程持久化草稿，本次仅打开总览页），允许安全隐藏并保留保护态。
    let effective_can_hide = ack.can_hide || (allow_hide && is_rules_unmounted);
    if !effective_can_hide {
        return Ok(AgentRuleDraftCloseAckResp {
            ok: true,
            hidden: false,
        });
    }

    if let Ok(mut pending) = state.pending_rules_close_req.lock() {
        if pending.as_deref() == Some(close_req_id.as_str()) {
            *pending = None;
        }
    }

    if ack.protected_from_reclaim || state.agent_rules.has_protected_draft() {
        hide_dashboard_preserving_draft(&app, &window);
    } else {
        hide_and_schedule_dashboard_reclaim(&app, &window);
    }

    Ok(AgentRuleDraftCloseAckResp {
        ok: true,
        hidden: true,
    })
}

/// 17) `agent_rules_draft_clear`（`DashOnly`）
/// 仅清理当前脏草稿记录以恢复无脏稿时的 15s 窗口回收，同时保留当前处于打开态的
/// `active_rules_session_id`，确保用户清空/提交后若再次键入首字符并立即关闭（< 320ms）
/// 仍必经 `dashboard://close-check` 握手（裁决 6）。
pub fn agent_rules_draft_clear(
    window: WebviewWindow,
    state: State<'_, Arc<AppRuntimeState>>,
    session_id: String,
    version: u64,
) -> Result<bool, AppError> {
    verify_dash_rules_window(&window)?;
    let res = state.agent_rules.draft_clear(&session_id, version)?;
    Ok(!res.stale_rejected)
}
