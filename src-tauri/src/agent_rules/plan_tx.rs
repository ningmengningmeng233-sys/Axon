//! 一次性 Rust PlanStore、不可变历史快照备份、批量事务日志、安全原子替换与中断恢复（P0-06 / P1-02 / P1-03）。

use super::managed_block::ManagedBlockConflict;
use super::registry::{
    validate_rule_target_path, MAX_RULE_FILE_BYTES,
};
use crate::config::atomic_write_bytes;
use crate::crypto_util::sha256_hex;
use crate::infra::time::{now_unix_ms, now_unix_secs};
use crate::AppError;
use serde::{Deserialize, Serialize};
use similar::TextDiff;
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

pub const REQUIRED_PLAN_WINDOW: &str = "dashboard";
pub const PLAN_TTL_SECS: u64 = 300;
pub const MAX_BACKUPS_PER_TARGET: usize = 30;
const BACKUPS_SUBDIR: &str = "agent_rules_backups";
const TX_SUBDIR: &str = "agent_rules_tx";

static BACKUP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanAction {
    #[serde(alias = "sync_managed", alias = "repair_managed")]
    SyncManagedBlock,
    #[serde(alias = "withdraw_managed")]
    WithdrawManagedBlock,
    #[serde(alias = "sync_mirror")]
    FullMirror,
    RestoreBackup,
    ConvertToMdc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoverAction {
    RollbackSafe,
    Dismiss,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TxStatus {
    InProgress,
    Committed,
    PartialFailure,
    RolledBack,
    Dismissed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TxItemState {
    Pending,
    BackedUp,
    Committed,
    Failed,
    RolledBack,
    RollbackSkippedExternalModified,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanItemPreviewDto {
    pub target_ids: Vec<String>,
    pub physical_key: String,
    pub canonical_path: String,
    pub expected_existed: bool,
    pub expected_original_sha256: Option<String>,
    pub final_sha256: String,
    pub final_byte_len: usize,
    pub unified_diff: String,
    pub soft_budget_exceeded: bool,
    pub has_changes: bool,
    pub conflict: Option<ManagedBlockConflict>,
    pub blocking_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewPlanResponse {
    pub plan_id: String,
    pub action: PlanAction,
    pub window_label: String,
    pub expires_at_secs: u64,
    pub has_blocking_issues: bool,
    pub items: Vec<PlanItemPreviewDto>,
}

#[derive(Debug, Clone)]
pub struct PreparedPlanItem {
    pub target_ids: Vec<String>,
    pub physical_key: String,
    pub canonical_path: PathBuf,
    pub expected_existed: bool,
    pub expected_original_sha256: Option<String>,
    pub final_bytes: Vec<u8>,
    pub final_sha256: String,
    pub unified_diff: String,
    pub soft_budget_exceeded: bool,
    pub has_changes: bool,
    pub conflict: Option<ManagedBlockConflict>,
    pub blocking_error: Option<String>,
}

#[derive(Debug, Clone)]
struct StoredPlan {
    plan_id: String,
    window_label: String,
    action: PlanAction,
    expires_at_secs: u64,
    consumed: bool,
    has_blocking_issues: bool,
    items: Vec<PreparedPlanItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupEntryDto {
    pub backup_id: String,
    pub target_hash: String,
    pub created_at_secs: u64,
    pub seq: u64,
    pub sha256: String,
    pub byte_len: usize,
    pub protected_by_open_tx: bool,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TxItemRecord {
    pub target_ids: Vec<String>,
    pub physical_key: String,
    pub canonical_path: String,
    pub existed_before: bool,
    pub original_sha256: Option<String>,
    pub backup_id: Option<String>,
    pub backup_path: Option<String>,
    pub written_sha256: String,
    pub state: TxItemState,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TxLog {
    pub tx_id: String,
    pub plan_id: String,
    pub action: PlanAction,
    pub created_at_ms: u64,
    pub status: TxStatus,
    pub items: Vec<TxItemRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitPlanResponse {
    pub tx_id: String,
    pub plan_id: String,
    pub status: TxStatus,
    pub single_file_atomic: bool,
    pub partial_success: bool,
    pub committed_count: usize,
    pub failed_count: usize,
    pub pending_count: usize,
    pub items: Vec<TxItemRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoverTxResponse {
    pub tx_id: String,
    pub status: TxStatus,
    pub rolled_back_count: usize,
    pub skipped_external_modified_count: usize,
    pub items: Vec<TxItemRecord>,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TestFault {
    FailBackupAtItem(usize),
    FailWriteAtItem(usize),
}

pub struct PlanStore {
    plans: Mutex<HashMap<String, StoredPlan>>,
    #[cfg(test)]
    test_fault: Mutex<Option<TestFault>>,
}

impl Default for PlanStore {
    fn default() -> Self {
        Self::new()
    }
}

impl PlanStore {
    pub fn new() -> Self {
        Self {
            plans: Mutex::new(HashMap::new()),
            #[cfg(test)]
            test_fault: Mutex::new(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_test_fault(&self, fault: Option<TestFault>) {
        if let Ok(mut g) = self.test_fault.lock() {
            *g = fault;
        }
    }

    #[cfg(test)]
    fn check_test_fault(&self) -> Option<TestFault> {
        self.test_fault.lock().ok().and_then(|g| *g)
    }

    pub fn invalidate_all(&self) {
        if let Ok(mut g) = self.plans.lock() {
            g.clear();
        }
    }

    pub fn register_plan(
        &self,
        window_label: &str,
        action: PlanAction,
        items: Vec<PreparedPlanItem>,
        ttl_secs: u64,
    ) -> Result<PreviewPlanResponse, AppError> {
        if window_label != REQUIRED_PLAN_WINDOW {
            return Err(AppError::Security(format!(
                "plan registration denied for window '{}' (required '{}')",
                window_label, REQUIRED_PLAN_WINDOW
            )));
        }
        if items.is_empty() {
            return Err(AppError::Config("plan contains no targets".into()));
        }

        let now = now_unix_secs();
        let expires_at_secs = now.saturating_add(ttl_secs);
        let plan_id = uuid::Uuid::new_v4().to_string();
        let has_blocking_issues = items
            .iter()
            .any(|it| it.conflict.is_some() || it.blocking_error.is_some());

        let preview_items: Vec<PlanItemPreviewDto> = items
            .iter()
            .map(|it| PlanItemPreviewDto {
                target_ids: it.target_ids.clone(),
                physical_key: it.physical_key.clone(),
                canonical_path: it.canonical_path.to_string_lossy().into_owned(),
                expected_existed: it.expected_existed,
                expected_original_sha256: it.expected_original_sha256.clone(),
                final_sha256: it.final_sha256.clone(),
                final_byte_len: it.final_bytes.len(),
                unified_diff: it.unified_diff.clone(),
                soft_budget_exceeded: it.soft_budget_exceeded,
                has_changes: it.has_changes,
                conflict: it.conflict.clone(),
                blocking_error: it.blocking_error.clone(),
            })
            .collect();

        let stored = StoredPlan {
            plan_id: plan_id.clone(),
            window_label: window_label.to_string(),
            action,
            expires_at_secs,
            consumed: false,
            has_blocking_issues,
            items,
        };

        let mut guard = self
            .plans
            .lock()
            .map_err(|_| AppError::State("plan store lock poisoned".into()))?;
        // Prune expired plans opportunistically to bound memory.
        guard.retain(|_, p| !p.consumed && p.expires_at_secs.saturating_add(60) >= now);
        guard.insert(plan_id.clone(), stored);

        Ok(PreviewPlanResponse {
            plan_id,
            action,
            window_label: window_label.to_string(),
            expires_at_secs,
            has_blocking_issues,
            items: preview_items,
        })
    }

    #[cfg(test)]
    pub(crate) fn force_expire_plan(&self, plan_id: &str) {
        if let Ok(mut g) = self.plans.lock() {
            if let Some(p) = g.get_mut(plan_id) {
                p.expires_at_secs = 0;
            }
        }
    }

    /// Commit a previously registered one-time plan.
    /// Deliberately accepts ONLY `plan_id` and `caller_window_label` — NEVER mutable content from frontend.
    pub fn commit_plan(
        &self,
        data_dir: &Path,
        plan_id: &str,
        caller_window_label: &str,
    ) -> Result<CommitPlanResponse, AppError> {
        if caller_window_label != REQUIRED_PLAN_WINDOW {
            return Err(AppError::Security(format!(
                "commit_plan denied for window '{}' (required '{}')",
                caller_window_label, REQUIRED_PLAN_WINDOW
            )));
        }

        let now = now_unix_secs();
        let plan = {
            let mut guard = self
                .plans
                .lock()
                .map_err(|_| AppError::State("plan store lock poisoned".into()))?;
            let entry = guard
                .get_mut(plan_id)
                .ok_or_else(|| AppError::State(format!("plan not found: {}", plan_id)))?;

            if entry.window_label != caller_window_label {
                return Err(AppError::Security(
                    "plan window binding mismatch".into(),
                ));
            }
            if entry.consumed {
                return Err(AppError::State(format!(
                    "plan_replayed: plan '{}' has already been consumed",
                    plan_id
                )));
            }
            if now > entry.expires_at_secs {
                entry.consumed = true;
                return Err(AppError::State(format!(
                    "plan_expired: plan '{}' expired at {}",
                    plan_id, entry.expires_at_secs
                )));
            }
            if entry.has_blocking_issues {
                return Err(AppError::State(
                    "plan has unresolved conflicts or blocking errors and cannot be committed"
                        .into(),
                ));
            }
            // Mark consumed immediately so replay is impossible even if pre-checks fail.
            entry.consumed = true;
            entry.clone()
        };

        // Pre-commit verification pass across ALL items before writing a single byte.
        for item in &plan.items {
            if item.final_bytes.len() > MAX_RULE_FILE_BYTES {
                return Err(AppError::Config(format!(
                    "final output for '{}' exceeds 512 KiB limit",
                    item.canonical_path.display()
                )));
            }
            if let Ok(sym) = fs::symlink_metadata(&item.canonical_path) {
                if sym.file_type().is_symlink() {
                    return Err(AppError::Security(format!(
                        "toctou_symlink_swap: target '{}' became a symlink before commit",
                        item.canonical_path.display()
                    )));
                }
            }
            let norm = validate_rule_target_path(&item.canonical_path, data_dir, false, true)?;
            if norm.physical_key != item.physical_key {
                return Err(AppError::Security(format!(
                    "physical_identity_changed: '{}' resolved to '{}' (expected '{}')",
                    item.canonical_path.display(),
                    norm.physical_key,
                    item.physical_key
                )));
            }

            let actual_exists = fs::symlink_metadata(&norm.canonical_path).is_ok();
            match (item.expected_existed, actual_exists) {
                (false, true) => {
                    return Err(AppError::State(format!(
                        "preempted_creation: target '{}' did not exist during preview but now exists on disk",
                        norm.canonical_path.display()
                    )));
                }
                (true, false) => {
                    return Err(AppError::State(format!(
                        "external_deleted: target '{}' existed during preview but is now missing",
                        norm.canonical_path.display()
                    )));
                }
                (true, true) => {
                    let disk_bytes = fs::read(&norm.canonical_path)?;
                    let disk_sha = sha256_hex(&disk_bytes);
                    if item.expected_original_sha256.as_deref() != Some(disk_sha.as_str()) {
                        return Err(AppError::State(format!(
                            "external_modified: target '{}' changed since preview (expected {:?}, actual {})",
                            norm.canonical_path.display(),
                            item.expected_original_sha256,
                            disk_sha
                        )));
                    }
                }
                (false, false) => {}
            }
        }

        // Build & persist initial transaction journal before modifying any target.
        let tx_id = uuid::Uuid::new_v4().to_string();
        let mut tx = TxLog {
            tx_id: tx_id.clone(),
            plan_id: plan.plan_id.clone(),
            action: plan.action,
            created_at_ms: now_unix_ms(),
            status: TxStatus::InProgress,
            items: plan
                .items
                .iter()
                .map(|it| TxItemRecord {
                    target_ids: it.target_ids.clone(),
                    physical_key: it.physical_key.clone(),
                    canonical_path: it.canonical_path.to_string_lossy().into_owned(),
                    existed_before: it.expected_existed,
                    original_sha256: it.expected_original_sha256.clone(),
                    backup_id: None,
                    backup_path: None,
                    written_sha256: it.final_sha256.clone(),
                    state: TxItemState::Pending,
                    error: None,
                })
                .collect(),
        };
        save_tx_log(data_dir, &tx)?;

        let mut had_failure = false;
        for (idx, item) in plan.items.iter().enumerate() {
            if had_failure {
                // Critical invariant (P1-02): once item N fails, item N+1 is NEVER written.
                break;
            }

            // 1. Write immutable backup first if file existed on disk (including pre-restore snapshot!).
            if item.expected_existed {
                #[cfg(test)]
                if self.check_test_fault() == Some(TestFault::FailBackupAtItem(idx)) {
                    tx.items[idx].state = TxItemState::Failed;
                    tx.items[idx].error = Some("injected backup failure; target untouched".into());
                    tx.status = TxStatus::PartialFailure;
                    let _ = save_tx_log(data_dir, &tx);
                    had_failure = true;
                    break;
                }

                let current_bytes = match fs::read(&item.canonical_path) {
                    Ok(b) => b,
                    Err(e) => {
                        tx.items[idx].state = TxItemState::Failed;
                        tx.items[idx].error =
                            Some(format!("failed to read target before backup: {}", e));
                        tx.status = TxStatus::PartialFailure;
                        let _ = save_tx_log(data_dir, &tx);
                        had_failure = true;
                        break;
                    }
                };
                match write_immutable_backup(data_dir, &item.physical_key, &current_bytes) {
                    Ok(entry) => {
                        tx.items[idx].backup_id = Some(entry.backup_id);
                        tx.items[idx].backup_path = Some(entry.path);
                        tx.items[idx].state = TxItemState::BackedUp;
                        if let Err(e) = save_tx_log(data_dir, &tx) {
                            tx.items[idx].state = TxItemState::Failed;
                            tx.items[idx].error =
                                Some(format!("failed to persist tx log after backup: {}", e));
                            tx.status = TxStatus::PartialFailure;
                            had_failure = true;
                            break;
                        }
                    }
                    Err(e) => {
                        // Backup failure -> NEVER write target file!
                        tx.items[idx].state = TxItemState::Failed;
                        tx.items[idx].error = Some(format!("backup failed (aborted write): {}", e));
                        tx.status = TxStatus::PartialFailure;
                        let _ = save_tx_log(data_dir, &tx);
                        had_failure = true;
                        break;
                    }
                }
            }

            // 2. Same-directory atomic write + fsync + replace + readback SHA-256 & permission verify.
            #[cfg(test)]
            if self.check_test_fault() == Some(TestFault::FailWriteAtItem(idx)) {
                tx.items[idx].state = TxItemState::Failed;
                tx.items[idx].error = Some("injected write failure".into());
                tx.status = TxStatus::PartialFailure;
                let _ = save_tx_log(data_dir, &tx);
                had_failure = true;
                break;
            }

            match atomic_replace_and_verify(&item.canonical_path, &item.final_bytes, &item.final_sha256)
            {
                Ok(()) => {
                    tx.items[idx].state = TxItemState::Committed;
                    if let Err(e) = save_tx_log(data_dir, &tx) {
                        tx.items[idx].error =
                            Some(format!("file written but tx log update failed: {}", e));
                        tx.status = TxStatus::PartialFailure;
                        had_failure = true;
                        break;
                    }
                }
                Err(e) => {
                    tx.items[idx].state = TxItemState::Failed;
                    tx.items[idx].error = Some(e.to_string());
                    tx.status = TxStatus::PartialFailure;
                    let _ = save_tx_log(data_dir, &tx);
                    had_failure = true;
                    break;
                }
            }
        }

        if !had_failure {
            tx.status = TxStatus::Committed;
            save_tx_log(data_dir, &tx)?;
        }

        // Enforce 30-backup retention while protecting any backups referenced by open transactions.
        for item in &plan.items {
            let _ = prune_backups_for_target(data_dir, &item.physical_key);
        }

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
        let pending_count = tx
            .items
            .iter()
            .filter(|i| i.state == TxItemState::Pending || i.state == TxItemState::BackedUp)
            .count();
        let single_file_atomic = tx.items.len() == 1 && !had_failure;
        let partial_success = tx.items.len() > 1 && committed_count > 0 && had_failure;

        Ok(CommitPlanResponse {
            tx_id,
            plan_id: tx.plan_id,
            status: tx.status,
            single_file_atomic,
            partial_success,
            committed_count,
            failed_count,
            pending_count,
            items: tx.items,
        })
    }
}

pub fn build_unified_diff(before_bytes: &[u8], after_bytes: &[u8], label: &str) -> String {
    let before = std::str::from_utf8(
        before_bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(before_bytes),
    )
    .unwrap_or("<non-utf8>");
    let after = std::str::from_utf8(
        after_bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(after_bytes),
    )
    .unwrap_or("<non-utf8>");
    TextDiff::from_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{}", label), &format!("b/{}", label))
        .to_string()
}

pub fn target_hash_for_key(physical_key: &str) -> String {
    sha256_hex(physical_key.as_bytes())[..16].to_string()
}

fn backups_dir_for_target(data_dir: &Path, physical_key: &str) -> (String, PathBuf) {
    let thash = target_hash_for_key(physical_key);
    let dir = data_dir.join(BACKUPS_SUBDIR).join(&thash);
    (thash, dir)
}

fn tx_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(TX_SUBDIR)
}

fn save_tx_log(data_dir: &Path, tx: &TxLog) -> Result<(), AppError> {
    let path = tx_dir(data_dir).join(format!("{}.json", tx.tx_id));
    let bytes = serde_json::to_vec_pretty(tx)?;
    atomic_write_bytes(&path, &bytes)
}

pub fn load_tx_log(data_dir: &Path, tx_id: &str) -> Result<TxLog, AppError> {
    if tx_id.is_empty()
        || !tx_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(AppError::Security("invalid tx_id".into()));
    }
    let path = tx_dir(data_dir).join(format!("{}.json", tx_id));
    let bytes = fs::read(&path)?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn list_open_transactions(data_dir: &Path) -> Vec<TxLog> {
    let dir = tx_dir(data_dir);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut open = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(bytes) = fs::read(&p) {
            if let Ok(tx) = serde_json::from_slice::<TxLog>(&bytes) {
                if matches!(tx.status, TxStatus::InProgress | TxStatus::PartialFailure) {
                    open.push(tx);
                }
            }
        }
    }
    open.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
    open
}

fn collect_protected_backup_ids(data_dir: &Path) -> HashSet<String> {
    let mut protected = HashSet::new();
    for tx in list_open_transactions(data_dir) {
        for item in tx.items {
            if let Some(bid) = item.backup_id {
                protected.insert(bid);
            }
        }
    }
    protected
}

pub fn write_immutable_backup(
    data_dir: &Path,
    physical_key: &str,
    content: &[u8],
) -> Result<BackupEntryDto, AppError> {
    let (thash, dir) = backups_dir_for_target(data_dir, physical_key);
    fs::create_dir_all(&dir)?;

    let ts = now_unix_secs();
    let seq = BACKUP_SEQ.fetch_add(1, Ordering::Relaxed);
    let full_sha = sha256_hex(content);
    let short_sha = &full_sha[..8];
    let backup_id = format!("{}-{:06}-{}", ts, seq, short_sha);
    let dest = dir.join(format!("{}.bak", backup_id));

    // Write via create_new + fsync so an immutable snapshot is never silently overwritten.
    let mut f = OpenOptions::new().write(true).create_new(true).open(&dest)?;
    f.write_all(content)?;
    f.sync_all()?;
    drop(f);

    // Readback verify snapshot integrity.
    let readback = fs::read(&dest)?;
    if sha256_hex(&readback) != full_sha {
        let _ = fs::remove_file(&dest);
        return Err(AppError::Io("backup snapshot readback hash mismatch".into()));
    }

    Ok(BackupEntryDto {
        backup_id,
        target_hash: thash,
        created_at_secs: ts,
        seq,
        sha256: full_sha,
        byte_len: content.len(),
        protected_by_open_tx: false,
        path: dest.to_string_lossy().into_owned(),
    })
}

fn parse_backup_filename(fname: &str) -> Option<(String, u64, u64)> {
    let stem = fname.strip_suffix(".bak")?;
    let mut parts = stem.split('-');
    let ts: u64 = parts.next()?.parse().ok()?;
    let seq: u64 = parts.next()?.parse().ok()?;
    let short_sha = parts.next()?;
    if short_sha.len() != 8 || parts.next().is_some() {
        return None;
    }
    Some((stem.to_string(), ts, seq))
}

pub fn list_backups_for_target(data_dir: &Path, physical_key: &str) -> Vec<BackupEntryDto> {
    let (thash, dir) = backups_dir_for_target(data_dir, physical_key);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let protected_ids = collect_protected_backup_ids(data_dir);
    let mut list = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some((backup_id, ts, seq)) = parse_backup_filename(fname) else {
            continue;
        };
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let protected = protected_ids.contains(&backup_id);
        list.push(BackupEntryDto {
            backup_id,
            target_hash: thash.clone(),
            created_at_secs: ts,
            seq,
            sha256: sha256_hex(&bytes),
            byte_len: bytes.len(),
            protected_by_open_tx: protected,
            path: path.to_string_lossy().into_owned(),
        });
    }
    // Newest first (by timestamp, then monotonic sequence number).
    list.sort_by(|a, b| {
        b.created_at_secs
            .cmp(&a.created_at_secs)
            .then_with(|| b.seq.cmp(&a.seq))
    });
    list
}

pub fn read_backup_bytes(
    data_dir: &Path,
    physical_key: &str,
    backup_id: &str,
) -> Result<Vec<u8>, AppError> {
    if parse_backup_filename(&format!("{}.bak", backup_id)).is_none() {
        return Err(AppError::Security("invalid backup_id format".into()));
    }
    let (_, dir) = backups_dir_for_target(data_dir, physical_key);
    let path = dir.join(format!("{}.bak", backup_id));
    if !path.is_file() {
        return Err(AppError::Config(format!("backup not found: {}", backup_id)));
    }
    let bytes = fs::read(&path)?;
    if bytes.len() > MAX_RULE_FILE_BYTES {
        return Err(AppError::Config("backup exceeds 512 KiB limit".into()));
    }
    Ok(bytes)
}

pub fn prune_backups_for_target(data_dir: &Path, physical_key: &str) -> Result<usize, AppError> {
    let entries = list_backups_for_target(data_dir, physical_key);
    if entries.len() <= MAX_BACKUPS_PER_TARGET {
        return Ok(0);
    }
    let mut removed = 0usize;
    for entry in entries.into_iter().skip(MAX_BACKUPS_PER_TARGET) {
        if entry.protected_by_open_tx {
            continue;
        }
        if fs::remove_file(&entry.path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Same-directory temp write -> `sync_all()` -> atomic rename -> readback SHA-256 & permission verification.
pub fn atomic_replace_and_verify(
    dest: &Path,
    data: &[u8],
    expected_sha256: &str,
) -> Result<(), AppError> {
    if data.len() > MAX_RULE_FILE_BYTES {
        return Err(AppError::Config("write payload exceeds 512 KiB limit".into()));
    }
    let parent = dest
        .parent()
        .ok_or_else(|| AppError::Io("target path has no parent directory".into()))?;
    fs::create_dir_all(parent)?;

    let prev_perms = fs::metadata(dest).ok().map(|m| m.permissions());

    let tmp_name = format!(".axon-rule-{}.tmp", uuid::Uuid::new_v4());
    let tmp_path = parent.join(tmp_name);

    let write_res = (|| -> Result<(), AppError> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);

        if let Some(perms) = prev_perms {
            if !perms.readonly() {
                let _ = fs::set_permissions(&tmp_path, perms);
            }
        }

        fs::rename(&tmp_path, dest)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return write_res;
    }

    // Readback SHA-256 verification and permission/type sanity check.
    let meta = fs::symlink_metadata(dest)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(AppError::Security(
            "post-write verification failed: destination is not a regular file".into(),
        ));
    }
    if meta.permissions().readonly() {
        return Err(AppError::Io(
            "post-write permission verification failed: destination became read-only".into(),
        ));
    }
    let readback = fs::read(dest)?;
    let actual_sha = sha256_hex(&readback);
    if actual_sha != expected_sha256 {
        return Err(AppError::Io(format!(
            "post-write readback SHA-256 mismatch (expected {}, actual {})",
            expected_sha256, actual_sha
        )));
    }
    Ok(())
}

/// Safe transaction recovery (P1-02):
/// - `Dismiss`: marks the transaction dismissed without touching disk.
/// - `RollbackSafe`: iterates committed items in reverse order and ONLY rolls back items
///   whose current disk SHA-256 STILL matches `written_sha256` (items modified externally are NEVER rolled back).
pub fn recover_transaction(
    data_dir: &Path,
    tx_id: &str,
    action: RecoverAction,
) -> Result<RecoverTxResponse, AppError> {
    let mut tx = load_tx_log(data_dir, tx_id)?;

    if action == RecoverAction::Dismiss {
        tx.status = TxStatus::Dismissed;
        save_tx_log(data_dir, &tx)?;
        for item in &tx.items {
            let _ = prune_backups_for_target(data_dir, &item.physical_key);
        }
        return Ok(RecoverTxResponse {
            tx_id: tx.tx_id,
            status: tx.status,
            rolled_back_count: 0,
            skipped_external_modified_count: 0,
            items: tx.items,
        });
    }

    let mut rolled_back_count = 0usize;
    let mut skipped_external_modified_count = 0usize;

    for item in tx.items.iter_mut().rev() {
        if item.state != TxItemState::Committed {
            continue;
        }
        let target_path = PathBuf::from(&item.canonical_path);
        let Ok(disk_bytes) = fs::read(&target_path) else {
            // File missing or unreadable -> ownership cannot be confirmed; skip safely.
            item.state = TxItemState::RollbackSkippedExternalModified;
            item.error = Some("target missing on disk; skipped rollback".into());
            skipped_external_modified_count += 1;
            continue;
        };

        let disk_sha = sha256_hex(&disk_bytes);
        if disk_sha != item.written_sha256 {
            // Critical safety invariant: NEVER roll back an item that was externally modified!
            item.state = TxItemState::RollbackSkippedExternalModified;
            item.error = Some(format!(
                "externally modified (disk {}, tx wrote {}); skipped rollback to protect user edits",
                disk_sha, item.written_sha256
            ));
            skipped_external_modified_count += 1;
            continue;
        }

        if !item.existed_before {
            fs::remove_file(&target_path)?;
            item.state = TxItemState::RolledBack;
            item.error = None;
            rolled_back_count += 1;
        } else {
            let Some(backup_path_str) = item.backup_path.as_deref() else {
                item.state = TxItemState::RollbackSkippedExternalModified;
                item.error = Some("missing backup path; cannot safely roll back".into());
                skipped_external_modified_count += 1;
                continue;
            };
            let backup_bytes = fs::read(backup_path_str)?;
            let backup_sha = sha256_hex(&backup_bytes);
            if item.original_sha256.as_deref() != Some(backup_sha.as_str()) {
                item.state = TxItemState::RollbackSkippedExternalModified;
                item.error = Some("backup integrity mismatch; skipped rollback".into());
                skipped_external_modified_count += 1;
                continue;
            }
            atomic_replace_and_verify(&target_path, &backup_bytes, &backup_sha)?;
            item.state = TxItemState::RolledBack;
            item.error = None;
            rolled_back_count += 1;
        }
    }

    tx.status = TxStatus::RolledBack;
    save_tx_log(data_dir, &tx)?;
    for item in &tx.items {
        let _ = prune_backups_for_target(data_dir, &item.physical_key);
    }

    Ok(RecoverTxResponse {
        tx_id: tx.tx_id,
        status: tx.status,
        rolled_back_count,
        skipped_external_modified_count,
        items: tx.items,
    })
}
