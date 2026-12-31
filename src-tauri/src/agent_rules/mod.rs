//! 通用 Agent 规则与提示词中心（`AgentRulesManager`）。
//!
//! 对齐 `.agent-team/artifacts/axon-260-all/contract.md` §3.1 / §3.2 全部 15+2 项接口：
//! - `registry`: 15+ 客户端声明式目标注册表、路径安全校验、物理去重、Codex/Gemini/Claude 规则分析
//! - `managed_block`: 配对标记托管区块、BOM/混合换行/无末换行保真、异常阻断与三方差异修复
//! - `mdc`: 最小保真 MDC Frontmatter 解析与作用域判断
//! - `presets_scan`: 本地预设库（默认 `<data_dir>/prompts/`）与有界可取消工作区扫描
//! - `plan_tx`: 一次性 Rust PlanStore、不可变历史快照、批量事务日志与中断安全恢复
//! - `draft`: 单调版本草稿会话与 15 秒窗口防回收保护

pub mod draft;
pub mod managed_block;
pub mod mdc;
pub mod plan_tx;
pub mod presets_scan;
pub mod registry;

#[cfg(test)]
mod tests;

use crate::crypto_util::sha256_hex;
use crate::infra::time::now_unix_secs;
use crate::AppError;
use draft::{
    DraftClearResult, DraftCloseAckRequest, DraftCloseAckResult, DraftRecord, DraftStore,
    DraftSyncRequest, DraftSyncResult,
};
use managed_block::{
    apply_managed_block_in_slice, detect_text_meta, inspect_managed_block_in_slice,
    withdraw_managed_block_in_slice, EolStyle, ManagedApplyOutcome, ManagedBlockConflict,
    ManagedBlockReport, ManagedBlockStatus, RepairSpan, DEFAULT_PROFILE_ID, UTF8_BOM,
};
use mdc::{convert_plain_to_mdc, parse_mdc, MdcMeta, MdcStatus};
use plan_tx::{
    build_unified_diff, list_backups_for_target, list_open_transactions, read_backup_bytes,
    recover_transaction as exec_recover_transaction, BackupEntryDto, CommitPlanResponse,
    PlanAction, PlanStore, PreparedPlanItem, PreviewPlanResponse, RecoverAction,
    RecoverTxResponse, TxLog, PLAN_TTL_SECS,
};
use presets_scan::{
    handle_preset_action, list_presets, scan_workspace_bounded, PresetActionRequest,
    PresetActionResponse, PresetDirInfo, PresetMeta, ScanCancelHub, WorkspaceScanRequest,
    WorkspaceScanResult, DEFAULT_SCAN_TIMEOUT_MS,
};
use registry::{
    check_claude_relative_imports, deduplicate_physical_writes, discover_targets,
    register_custom_target_entry, remove_custom_target_entry, validate_rule_target_path,
    ClaudeImportCheck, InstanceRuleMount, LoadStatus, PhysicalWriteCandidate, RuleFormat,
    RuleTargetDto, TargetScope, CODEX_PROJECT_DOC_MAX_BYTES, DEFAULT_SOFT_BUDGET_BYTES,
    MAX_RULE_FILE_BYTES, WINDSURF_SOFT_BUDGET_BYTES,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const RULES_NAV_TTL_SECS: u64 = 30;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulesNavHint {
    pub instance_id: Option<String>,
    pub target_id: Option<String>,
    pub created_at_secs: u64,
    pub expires_at_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoftBudgetNote {
    pub client_id: String,
    pub soft_budget_bytes: usize,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRulesStateDto {
    pub targets: Vec<RuleTargetDto>,
    pub preset_dirs: Vec<PresetDirInfo>,
    pub presets: Vec<PresetMeta>,
    pub drafts: Vec<DraftRecord>,
    pub draft_persist_enabled: bool,
    pub open_transactions: Vec<TxLog>,
    pub max_file_bytes: usize,
    pub soft_budget_notes: Vec<SoftBudgetNote>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadTargetResponse {
    pub target_id: String,
    pub client_id: String,
    pub path: String,
    pub physical_key: String,
    pub exists: bool,
    pub format: RuleFormat,
    pub content: String,
    pub sha256: String,
    pub byte_len: usize,
    pub char_count: usize,
    pub eol_style: EolStyle,
    pub has_bom: bool,
    pub has_trailing_newline: bool,
    pub soft_budget_bytes: usize,
    pub managed_block: ManagedBlockReport,
    pub mdc_meta: Option<MdcMeta>,
    pub load_status: LoadStatus,
    pub load_notes: Vec<String>,
    pub claude_imports: Vec<ClaudeImportCheck>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RegisterCustomTargetRequest {
    pub path: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub format_hint: Option<RuleFormat>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PreviewPlanRequest {
    pub action: PlanAction,
    pub target_ids: Vec<String>,
    pub draft_content: String,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub repair_span: Option<RepairSpan>,
    #[serde(default)]
    pub mdc_description: Option<String>,
    #[serde(default)]
    pub mdc_globs: Option<Vec<String>>,
    #[serde(default)]
    pub mdc_always_apply: Option<bool>,
}

pub struct AgentRulesManager {
    data_dir: PathBuf,
    home_dir_override: Option<PathBuf>,
    plan_store: PlanStore,
    draft_store: DraftStore,
    scan_hub: ScanCancelHub,
    instances: Mutex<Vec<InstanceRuleMount>>,
    pending_nav: Mutex<Option<RulesNavHint>>,
    /// Tracks physical_key -> last verified written sha256 so `LoadStatus::Written`
    /// is reported ONLY when disk readback still matches.
    written_verified: Mutex<HashMap<String, String>>,
}

impl AgentRulesManager {
    pub fn new(data_dir: PathBuf) -> Self {
        let draft_store = DraftStore::new(data_dir.clone());
        Self {
            data_dir,
            home_dir_override: None,
            plan_store: PlanStore::new(),
            draft_store,
            scan_hub: ScanCancelHub::new(),
            instances: Mutex::new(Vec::new()),
            pending_nav: Mutex::new(None),
            written_verified: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_home_dir_override(mut self, home_dir: PathBuf) -> Self {
        self.home_dir_override = Some(home_dir);
        self
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn set_instance_mounts(&self, mounts: Vec<InstanceRuleMount>) {
        if let Ok(mut g) = self.instances.lock() {
            *g = mounts;
        }
    }

    /// Store a short-lived one-time navigation hint for `open_dashboard_rules` (deduplicates prior hints).
    pub fn set_dashboard_rules_nav(
        &self,
        instance_id: Option<String>,
        target_id: Option<String>,
    ) -> RulesNavHint {
        let now = now_unix_secs();
        let hint = RulesNavHint {
            instance_id: instance_id.filter(|s| !s.trim().is_empty()),
            target_id: target_id.filter(|s| !s.trim().is_empty()),
            created_at_secs: now,
            expires_at_secs: now.saturating_add(RULES_NAV_TTL_SECS),
        };
        if let Ok(mut g) = self.pending_nav.lock() {
            *g = Some(hint.clone());
        }
        hint
    }

    /// Consume and destroy the pending one-time navigation hint (`consume_dashboard_rules_nav`).
    pub fn consume_dashboard_rules_nav(&self) -> Option<RulesNavHint> {
        let taken = self.pending_nav.lock().ok().and_then(|mut g| g.take())?;
        if now_unix_secs() > taken.expires_at_secs {
            return None;
        }
        Some(taken)
    }

    /// Called when dashboard rules tab reopens to invalidate stale `plan_id`s.
    pub fn invalidate_plans_on_reopen(&self) {
        self.plan_store.invalidate_all();
    }

    /// Called by `windows/ops.rs` before the 15-second hidden dashboard reclaim.
    pub fn has_protected_draft(&self) -> bool {
        self.draft_store.has_protected_draft()
    }

    fn current_targets(&self, workspace_root: Option<&Path>) -> Vec<RuleTargetDto> {
        let instances = self
            .instances
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let mut targets = discover_targets(
            &self.data_dir,
            self.home_dir_override.as_deref(),
            workspace_root,
            &instances,
        );

        let verified_map = self
            .written_verified
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        for t in &mut targets {
            if let Some(expected_sha) = verified_map.get(&t.physical_key) {
                if let Ok(bytes) = fs::read(&t.path) {
                    if sha256_hex(&bytes) == *expected_sha {
                        t.load_status = LoadStatus::Written;
                        t.load_notes
                            .push("Verified on disk: matches last committed write".into());
                    }
                }
            }
        }
        targets
    }

    fn find_target(
        &self,
        target_id: &str,
        workspace_root: Option<&Path>,
    ) -> Result<RuleTargetDto, AppError> {
        self.current_targets(workspace_root)
            .into_iter()
            .find(|t| t.target_id == target_id)
            .ok_or_else(|| AppError::Config(format!("unknown rule target_id: {}", target_id)))
    }

    /// `agent_rules_get_state`
    pub fn get_state(&self, workspace_root: Option<&Path>) -> AgentRulesStateDto {
        let targets = self.current_targets(workspace_root);
        let (preset_dirs, presets) = list_presets(&self.data_dir);
        let drafts = self.draft_store.list_records();
        let draft_persist_enabled = self.draft_store.is_persist_enabled();
        let open_transactions = list_open_transactions(&self.data_dir);

        let soft_budget_notes = vec![
            SoftBudgetNote {
                client_id: "windsurf".into(),
                soft_budget_bytes: WINDSURF_SOFT_BUDGET_BYTES,
                note: "Windsurf enforces a 12 KiB soft budget per rule file".into(),
            },
            SoftBudgetNote {
                client_id: "codex".into(),
                soft_budget_bytes: CODEX_PROJECT_DOC_MAX_BYTES,
                note: "Codex merges root-to-cwd AGENTS*.md under a 32 KiB combined budget".into(),
            },
            SoftBudgetNote {
                client_id: "default".into(),
                soft_budget_bytes: DEFAULT_SOFT_BUDGET_BYTES,
                note: "Recommended soft budget 32 KiB; hard file read/write limit 512 KiB".into(),
            },
        ];

        AgentRulesStateDto {
            targets,
            preset_dirs,
            presets,
            drafts,
            draft_persist_enabled,
            open_transactions,
            max_file_bytes: MAX_RULE_FILE_BYTES,
            soft_budget_notes,
        }
    }

    /// `agent_rules_read_target`
    pub fn read_target(
        &self,
        target_id: &str,
        workspace_root: Option<&Path>,
    ) -> Result<ReadTargetResponse, AppError> {
        let target = self.find_target(target_id, workspace_root)?;
        let norm = validate_rule_target_path(
            Path::new(&target.path),
            &self.data_dir,
            target.is_custom,
            !target.is_custom,
        )?;

        let exists = norm.canonical_path.is_file();
        let raw = if exists {
            let meta = fs::metadata(&norm.canonical_path)?;
            if (meta.len() as usize) > MAX_RULE_FILE_BYTES {
                return Err(AppError::Config(format!(
                    "target file '{}' exceeds 512 KiB limit ({} bytes)",
                    norm.canonical_path.display(),
                    meta.len()
                )));
            }
            fs::read(&norm.canonical_path)?
        } else {
            Vec::new()
        };

        let text_meta = detect_text_meta(&raw)?;
        let text_slice = raw.strip_prefix(UTF8_BOM).unwrap_or(&raw);
        let content = std::str::from_utf8(text_slice)
            .map_err(|_| AppError::Config("target file is not valid UTF-8".into()))?
            .to_string();

        let mdc_meta = if target.format == RuleFormat::Mdc && exists {
            Some(parse_mdc(&raw)?)
        } else {
            None
        };
        let search_from = mdc_meta
            .as_ref()
            .filter(|m| m.has_frontmatter && m.status == MdcStatus::Valid)
            .map(|m| m.body_start_byte)
            .unwrap_or(0);
        let managed_block = inspect_managed_block_in_slice(&raw, search_from, DEFAULT_PROFILE_ID)?;

        let mut claude_imports = Vec::new();
        let mut load_notes = target.load_notes.clone();
        if target.client_id == "claude-code" && exists {
            let auth_root = if target.scope == TargetScope::Workspace {
                workspace_root
                    .map(Path::to_path_buf)
                    .or_else(|| norm.canonical_path.parent().map(Path::to_path_buf))
            } else {
                norm.canonical_path.parent().map(Path::to_path_buf)
            };
            if let Some(root) = auth_root {
                claude_imports = check_claude_relative_imports(
                    &norm.canonical_path,
                    &content,
                    &root,
                    &self.data_dir,
                );
                if !claude_imports.is_empty() {
                    let existing_cnt = claude_imports.iter().filter(|c| c.exists).count();
                    load_notes.push(format!(
                        "Claude @import existence check: {}/{} verified (no content expanded)",
                        existing_cnt,
                        claude_imports.len()
                    ));
                }
            }
        }

        if let Some(ref mm) = mdc_meta {
            if mm.status == MdcStatus::Unanalyzable {
                load_notes.push(format!(
                    "MDC frontmatter unanalyzable ({}); auto-write/conversion blocked (read-only preview & save-as allowed)",
                    mm.reason.as_deref().unwrap_or("unknown")
                ));
            }
        }

        Ok(ReadTargetResponse {
            target_id: target.target_id,
            client_id: target.client_id,
            path: norm.canonical_path.to_string_lossy().into_owned(),
            physical_key: norm.physical_key,
            exists,
            format: target.format,
            content,
            sha256: text_meta.sha256,
            byte_len: text_meta.byte_len,
            char_count: text_meta.char_count,
            eol_style: text_meta.eol_style,
            has_bom: text_meta.has_bom,
            has_trailing_newline: text_meta.has_trailing_newline,
            soft_budget_bytes: target.soft_budget_bytes,
            managed_block,
            mdc_meta,
            load_status: target.load_status,
            load_notes,
            claude_imports,
        })
    }

    /// `agent_rules_register_custom_target`
    pub fn register_custom_target(
        &self,
        req: RegisterCustomTargetRequest,
        workspace_root: Option<&Path>,
    ) -> Result<RuleTargetDto, AppError> {
        let entry = register_custom_target_entry(
            &self.data_dir,
            Path::new(&req.path),
            req.label,
            req.format_hint,
        )?;
        self.find_target(&entry.target_id, workspace_root)
    }

    /// `agent_rules_remove_custom_target`
    pub fn remove_custom_target(&self, target_id: &str) -> Result<bool, AppError> {
        remove_custom_target_entry(&self.data_dir, target_id)
    }

    /// `agent_rules_preview_plan`
    pub fn preview_plan(
        &self,
        req: PreviewPlanRequest,
        window_label: &str,
        workspace_root: Option<&Path>,
    ) -> Result<PreviewPlanResponse, AppError> {
        if req.target_ids.is_empty() {
            return Err(AppError::Config("target_ids must not be empty".into()));
        }
        if req.draft_content.len() > MAX_RULE_FILE_BYTES {
            return Err(AppError::Config(format!(
                "draft_content exceeds 512 KiB limit ({} bytes)",
                req.draft_content.len()
            )));
        }
        if req.action == PlanAction::RestoreBackup {
            return Err(AppError::Config(
                "use preview_restore for restore_backup plans".into(),
            ));
        }

        let profile_id = req.profile_id.as_deref().unwrap_or(DEFAULT_PROFILE_ID);
        let all_targets = self.current_targets(workspace_root);

        struct PerTargetEval {
            target: RuleTargetDto,
            physical_key: String,
            existed: bool,
            original_bytes: Vec<u8>,
            original_sha256: Option<String>,
            conflict: Option<ManagedBlockConflict>,
            blocking_error: Option<String>,
        }

        let mut evals: Vec<PerTargetEval> = Vec::with_capacity(req.target_ids.len());
        let mut candidates: Vec<PhysicalWriteCandidate> = Vec::with_capacity(req.target_ids.len());

        for tid in &req.target_ids {
            let target = all_targets
                .iter()
                .find(|t| &t.target_id == tid)
                .cloned()
                .ok_or_else(|| AppError::Config(format!("unknown rule target_id: {}", tid)))?;

            let norm = validate_rule_target_path(
                Path::new(&target.path),
                &self.data_dir,
                target.is_custom,
                !target.is_custom,
            )?;

            let existed = norm.canonical_path.is_file();
            let original_bytes = if existed {
                let meta = fs::metadata(&norm.canonical_path)?;
                if (meta.len() as usize) > MAX_RULE_FILE_BYTES {
                    return Err(AppError::Config(format!(
                        "existing file '{}' exceeds 512 KiB limit",
                        norm.canonical_path.display()
                    )));
                }
                fs::read(&norm.canonical_path)?
            } else {
                Vec::new()
            };
            let original_sha256 = existed.then(|| sha256_hex(&original_bytes));

            let mut conflict: Option<ManagedBlockConflict> = None;
            let mut blocking_error: Option<String> = None;

            let mdc_check = if target.format == RuleFormat::Mdc && existed {
                Some(parse_mdc(&original_bytes)?)
            } else {
                None
            };

            let final_bytes: Vec<u8> = match req.action {
                PlanAction::SyncManagedBlock => {
                    if let Some(ref mm) = mdc_check {
                        if mm.status == MdcStatus::Unanalyzable {
                            blocking_error = Some(format!(
                                "unanalyzable_mdc: {} (auto-write stopped; read-only preview & save-as allowed)",
                                mm.reason.as_deref().unwrap_or("unknown")
                            ));
                            original_bytes.clone()
                        } else {
                            let from = if mm.has_frontmatter { mm.body_start_byte } else { 0 };
                            match apply_managed_block_in_slice(
                                &original_bytes,
                                from,
                                profile_id,
                                &req.draft_content,
                                req.repair_span,
                            )? {
                                ManagedApplyOutcome::Ready(bytes) => bytes,
                                ManagedApplyOutcome::Conflict(c) => {
                                    conflict = Some(c);
                                    original_bytes.clone()
                                }
                            }
                        }
                    } else {
                        match apply_managed_block_in_slice(
                            &original_bytes,
                            0,
                            profile_id,
                            &req.draft_content,
                            req.repair_span,
                        )? {
                            ManagedApplyOutcome::Ready(bytes) => bytes,
                            ManagedApplyOutcome::Conflict(c) => {
                                conflict = Some(c);
                                original_bytes.clone()
                            }
                        }
                    }
                }
                PlanAction::WithdrawManagedBlock => {
                    if let Some(ref mm) = mdc_check {
                        if mm.status == MdcStatus::Unanalyzable {
                            blocking_error = Some(format!(
                                "unanalyzable_mdc: {} (auto-withdraw stopped)",
                                mm.reason.as_deref().unwrap_or("unknown")
                            ));
                            original_bytes.clone()
                        } else {
                            let from = if mm.has_frontmatter { mm.body_start_byte } else { 0 };
                            match withdraw_managed_block_in_slice(&original_bytes, from, profile_id)?
                            {
                                ManagedApplyOutcome::Ready(bytes) => bytes,
                                ManagedApplyOutcome::Conflict(c) => {
                                    conflict = Some(c);
                                    original_bytes.clone()
                                }
                            }
                        }
                    } else {
                        match withdraw_managed_block_in_slice(&original_bytes, 0, profile_id)? {
                            ManagedApplyOutcome::Ready(bytes) => bytes,
                            ManagedApplyOutcome::Conflict(c) => {
                                conflict = Some(c);
                                original_bytes.clone()
                            }
                        }
                    }
                }
                PlanAction::FullMirror => {
                    // Full mirror is byte-exact and strictly separated from MDC format conversion.
                    // If overwriting an existing unanalyzable MDC file, stop automatic overwrite.
                    if let Some(ref mm) = mdc_check {
                        if mm.status == MdcStatus::Unanalyzable {
                            blocking_error = Some(format!(
                                "unanalyzable_mdc: {} (auto-write stopped; read-only preview & save-as allowed)",
                                mm.reason.as_deref().unwrap_or("unknown")
                            ));
                        }
                    }
                    req.draft_content.as_bytes().to_vec()
                }
                PlanAction::ConvertToMdc => {
                    if let Some(ref mm) = mdc_check {
                        if mm.status == MdcStatus::Unanalyzable {
                            blocking_error = Some(format!(
                                "unanalyzable_mdc: {} (auto-conversion stopped)",
                                mm.reason.as_deref().unwrap_or("unknown")
                            ));
                            original_bytes.clone()
                        } else {
                            let globs = req.mdc_globs.as_deref().unwrap_or(&[]);
                            let always_apply = req.mdc_always_apply.unwrap_or(false);
                            match convert_plain_to_mdc(
                                req.draft_content.as_bytes(),
                                req.mdc_description.as_deref(),
                                globs,
                                always_apply,
                            ) {
                                Ok(b) => b,
                                Err(e) => {
                                    blocking_error = Some(e.to_string());
                                    original_bytes.clone()
                                }
                            }
                        }
                    } else {
                        let globs = req.mdc_globs.as_deref().unwrap_or(&[]);
                        let always_apply = req.mdc_always_apply.unwrap_or(false);
                        match convert_plain_to_mdc(
                            req.draft_content.as_bytes(),
                            req.mdc_description.as_deref(),
                            globs,
                            always_apply,
                        ) {
                            Ok(b) => b,
                            Err(e) => {
                                blocking_error = Some(e.to_string());
                                original_bytes.clone()
                            }
                        }
                    }
                }
                PlanAction::RestoreBackup => unreachable!(),
            };

            if final_bytes.len() > MAX_RULE_FILE_BYTES {
                return Err(AppError::Config(format!(
                    "generated content for '{}' exceeds 512 KiB limit ({} bytes)",
                    target.target_id,
                    final_bytes.len()
                )));
            }
            let final_sha256 = sha256_hex(&final_bytes);

            candidates.push(PhysicalWriteCandidate {
                target_id: target.target_id.clone(),
                canonical_path: norm.canonical_path,
                physical_key: norm.physical_key.clone(),
                final_bytes,
                final_sha256,
            });

            evals.push(PerTargetEval {
                target,
                physical_key: norm.physical_key,
                existed,
                original_bytes,
                original_sha256,
                conflict,
                blocking_error,
            });
        }

        // Physical deduplication:
        // - Multiple aliases resolving to the same file with identical output -> written ONCE.
        // - Same physical file with different expected outputs -> error with ZERO writes.
        let deduped = deduplicate_physical_writes(candidates)?;

        let mut eval_by_key: HashMap<String, PerTargetEval> = HashMap::new();
        for ev in evals {
            if let Some(existing) = eval_by_key.get_mut(&ev.physical_key) {
                if existing.conflict.is_none() {
                    existing.conflict = ev.conflict;
                }
                if existing.blocking_error.is_none() {
                    existing.blocking_error = ev.blocking_error;
                }
                existing.target.soft_budget_bytes = existing
                    .target
                    .soft_budget_bytes
                    .min(ev.target.soft_budget_bytes);
            } else {
                eval_by_key.insert(ev.physical_key.clone(), ev);
            }
        }

        let mut prepared = Vec::with_capacity(deduped.len());
        for d in deduped {
            let ev = eval_by_key
                .remove(&d.physical_key)
                .ok_or_else(|| AppError::State("deduplicated target metadata missing".into()))?;
            let label = d
                .canonical_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("rule");
            let unified_diff = build_unified_diff(&ev.original_bytes, &d.final_bytes, label);
            let has_changes = ev.original_bytes != d.final_bytes || !ev.existed;
            let soft_budget_exceeded = d.final_bytes.len() > ev.target.soft_budget_bytes;

            prepared.push(PreparedPlanItem {
                target_ids: d.target_ids,
                physical_key: d.physical_key,
                canonical_path: d.canonical_path,
                expected_existed: ev.existed,
                expected_original_sha256: ev.original_sha256,
                final_bytes: d.final_bytes,
                final_sha256: d.final_sha256,
                unified_diff,
                soft_budget_exceeded,
                has_changes,
                conflict: ev.conflict,
                blocking_error: ev.blocking_error,
            });
        }

        self.plan_store
            .register_plan(window_label, req.action, prepared, PLAN_TTL_SECS)
    }

    /// `agent_rules_commit_plan` — NEVER accepts mutable content from caller.
    pub fn commit_plan(
        &self,
        plan_id: &str,
        window_label: &str,
    ) -> Result<CommitPlanResponse, AppError> {
        let res = self
            .plan_store
            .commit_plan(&self.data_dir, plan_id, window_label)?;
        if let Ok(mut map) = self.written_verified.lock() {
            for item in &res.items {
                if item.state == plan_tx::TxItemState::Committed {
                    map.insert(item.physical_key.clone(), item.written_sha256.clone());
                }
            }
        }
        Ok(res)
    }

    /// `agent_rules_recover_transaction`
    pub fn recover_transaction(
        &self,
        tx_id: &str,
        action: RecoverAction,
    ) -> Result<RecoverTxResponse, AppError> {
        exec_recover_transaction(&self.data_dir, tx_id, action)
    }

    /// `agent_rules_list_backups`
    pub fn list_backups(
        &self,
        target_id: &str,
        workspace_root: Option<&Path>,
    ) -> Result<Vec<BackupEntryDto>, AppError> {
        let target = self.find_target(target_id, workspace_root)?;
        Ok(list_backups_for_target(&self.data_dir, &target.physical_key))
    }

    /// `agent_rules_preview_restore`
    pub fn preview_restore(
        &self,
        target_id: &str,
        backup_id: &str,
        window_label: &str,
        workspace_root: Option<&Path>,
    ) -> Result<PreviewPlanResponse, AppError> {
        let target = self.find_target(target_id, workspace_root)?;
        let norm = validate_rule_target_path(
            Path::new(&target.path),
            &self.data_dir,
            target.is_custom,
            !target.is_custom,
        )?;
        let backup_bytes = read_backup_bytes(&self.data_dir, &norm.physical_key, backup_id)?;

        let existed = norm.canonical_path.is_file();
        let current_bytes = if existed {
            fs::read(&norm.canonical_path)?
        } else {
            Vec::new()
        };
        let original_sha = existed.then(|| sha256_hex(&current_bytes));
        let final_sha = sha256_hex(&backup_bytes);
        let label = norm
            .canonical_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("rule");
        let unified_diff = build_unified_diff(&current_bytes, &backup_bytes, label);
        let has_changes = current_bytes != backup_bytes || !existed;
        let soft_budget_exceeded = backup_bytes.len() > target.soft_budget_bytes;

        let item = PreparedPlanItem {
            target_ids: vec![target.target_id],
            physical_key: norm.physical_key,
            canonical_path: norm.canonical_path,
            expected_existed: existed,
            expected_original_sha256: original_sha,
            final_bytes: backup_bytes,
            final_sha256: final_sha,
            unified_diff,
            soft_budget_exceeded,
            has_changes,
            conflict: None,
            blocking_error: None,
        };

        self.plan_store
            .register_plan(window_label, PlanAction::RestoreBackup, vec![item], PLAN_TTL_SECS)
    }

    /// `agent_rules_preset_action`
    pub fn preset_action(&self, req: PresetActionRequest) -> Result<PresetActionResponse, AppError> {
        handle_preset_action(&self.data_dir, req)
    }

    /// `agent_rules_scan_workspace`
    pub fn scan_workspace(
        &self,
        req: WorkspaceScanRequest,
    ) -> Result<WorkspaceScanResult, AppError> {
        let flag = self.scan_hub.register(&req.scan_id);
        let res = scan_workspace_bounded(&req, &self.data_dir, &flag, DEFAULT_SCAN_TIMEOUT_MS);
        self.scan_hub.unregister(&req.scan_id);
        res
    }

    /// `agent_rules_cancel_scan`
    pub fn cancel_scan(&self, scan_id: &str) -> bool {
        self.scan_hub.cancel(scan_id)
    }

    /// `agent_rules_draft_sync`
    pub fn draft_sync(&self, req: DraftSyncRequest) -> Result<DraftSyncResult, AppError> {
        self.draft_store.sync_draft(req)
    }

    /// `agent_rules_draft_close_ack`
    pub fn draft_close_ack(&self, req: DraftCloseAckRequest) -> DraftCloseAckResult {
        self.draft_store.ack_close(req)
    }

    /// `agent_rules_draft_clear`
    pub fn draft_clear(
        &self,
        session_id: &str,
        version: u64,
    ) -> Result<DraftClearResult, AppError> {
        self.draft_store.clear_draft(session_id, version)
    }

    #[cfg(test)]
    pub(crate) fn plan_store_for_test(&self) -> &PlanStore {
        &self.plan_store
    }
}

/// Convenience helper for checking if a managed block report is clean (absent or valid).
pub fn is_managed_block_clean(report: &ManagedBlockReport) -> bool {
    matches!(
        report.status,
        ManagedBlockStatus::Absent | ManagedBlockStatus::Valid
    )
}
