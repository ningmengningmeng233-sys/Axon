use crate::config::generate_mcp_token_192bit;
use crate::security::approval_input::{
    validate_path_input, validate_tool_name, ApprovalFieldKind, ApprovalInputError,
};
use crate::security::cmd_guard::{CmdGuard, RiskLevel};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

pub const DEFAULT_PARK_AFTER: Duration = Duration::from_secs(45);
pub const DEFAULT_REMIND_AFTER: Duration = Duration::from_secs(600);
pub const DEFAULT_PASS_TTL: Duration = Duration::from_secs(600);
pub const CONCURRENT_MUTATION_WARNING: &str =
    "检测到同工作区并发写入/执行，已临时转为本机审批以防后台双路冲突";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApprovalKind {
    FileWrite,
    ScriptWrite,
    BinaryWrite { chunk_token: Option<String> },
    Delete,
    Move,
    Command(RiskLevel),
    PhoneSensitive(String),
    OAuthPairing,
    WindowScreenshot,
}

impl Default for ApprovalKind {
    fn default() -> Self {
        Self::FileWrite
    }
}

impl ApprovalKind {
    pub fn is_mutating(&self) -> bool {
        match self {
            Self::FileWrite
            | Self::ScriptWrite
            | Self::BinaryWrite { .. }
            | Self::Delete
            | Self::Move
            | Self::PhoneSensitive(_) => true,
            Self::Command(level) => !matches!(level, RiskLevel::Green),
            Self::OAuthPairing | Self::WindowScreenshot => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct ApprovalFingerprint {
    pub workspace_id: String,
    pub tool_name: String,
    pub canonical_args_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VerifiedApprovalFacts {
    pub action_label: String,
    pub files_preview: Vec<String>,
    pub total_files: usize,
    pub risk_level: RiskLevel,
    pub risk_reason: String,
    pub raw_command: Option<String>,
    pub raw_diff: Option<String>,
}

impl Default for VerifiedApprovalFacts {
    fn default() -> Self {
        Self {
            action_label: String::new(),
            files_preview: Vec::new(),
            total_files: 0,
            risk_level: RiskLevel::Yellow,
            risk_reason: String::new(),
            raw_command: None,
            raw_diff: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ApprovalRequest {
    pub id: String,
    pub workspace_id: String,
    pub kind: ApprovalKind,
    pub title: String,
    pub detail: String,
    pub diff_preview: Option<String>,
    pub allow_session_grant: bool,
    #[serde(default)]
    pub allow_similar_prefix: Option<String>,
    pub editable_command: Option<String>,
    pub ai_reason: Option<String>,
    pub verified_facts: VerifiedApprovalFacts,
    pub fingerprint: Option<ApprovalFingerprint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApprovalDecision {
    ApprovedOnce,
    ApprovedSession { chunk_token: Option<String> },
    ApprovedEdited { edited_command: String },
    Denied,
    ParkedRetry,
    KillSwitched,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum SessionGrantKey {
    FileWrite(String),
    Move(String),
    Delete(String),
    BinaryWrite(String),
    YellowCommand(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanApprovalBinding {
    pub plan_id: String,
    pub plan_digest: [u8; 32],
    pub instance_id: String,
    pub epoch: u64,
    pub expires_at_unix_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanApprovalReceipt {
    pub plan_id: String,
    pub request_id: String,
    pub plan_digest: [u8; 32],
    pub instance_id: String,
    pub epoch: u64,
    pub permission_epoch: u64,
    pub expires_at_unix_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanReceiptError {
    KillSwitched,
    MissingOrAlreadyConsumed,
    PlanMismatch,
    DigestMismatch,
    InstanceMismatch,
    EpochMismatch,
    PermissionEpochStale,
    Expired,
}

fn current_unix_ms_i64() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

struct PendingEntry {
    request: ApprovalRequest,
    workspace_id: String,
    kind: ApprovalKind,
    allow_session_grant: bool,
    target_path: Option<PathBuf>,
    plan_binding: Option<PlanApprovalBinding>,
    txs: Vec<oneshot::Sender<ApprovalDecision>>,
    created_at: Instant,
    parked: bool,
    reminded_10m: bool,
}

impl PendingEntry {
    fn fingerprint_matches(&self, fp: &ApprovalFingerprint) -> bool {
        self.request.fingerprint.as_ref() == Some(fp)
    }
}

struct OneTimePass {
    expires_at: Instant,
    edited_command: Option<String>,
}

type ReminderSinkFn = Arc<dyn Fn(&ApprovalRequest) + Send + Sync>;

struct GateInner {
    pending: HashMap<String, PendingEntry>,
    pending_order: VecDeque<String>,
    session_grants: HashSet<SessionGrantKey>,
    trusted_workspaces: HashSet<String>,
    full_auto_workspaces: HashSet<String>,
    allowed_command_prefixes: HashMap<String, HashSet<String>>,
    // (workspace_id, normalized_target_path) -> valid chunk_token
    binary_chunks: HashMap<(String, String), String>,
    one_time_passes: HashMap<ApprovalFingerprint, OneTimePass>,
    plan_receipts: HashMap<String, PlanApprovalReceipt>,
    permission_epoch: u64,
    reminder_sink: Option<ReminderSinkFn>,
    inflight_mutations: HashMap<String, HashMap<u64, String>>,
    next_mutation_seq: u64,
}

/// RAII scope guard for tracking in-flight mutating tool calls per workspace
/// (upstream Gemini-Bridge #61 concurrent same-session mutation escalation).
pub struct MutatingScopeGuard {
    inner: Arc<Mutex<GateInner>>,
    workspace_id: String,
    slot_id: u64,
    overlap_tools: Vec<String>,
}

impl MutatingScopeGuard {
    pub fn slot_id(&self) -> u64 {
        self.slot_id
    }

    pub fn has_overlap(&self) -> bool {
        !self.overlap_tools.is_empty()
    }

    pub fn overlap_tools(&self) -> &[String] {
        &self.overlap_tools
    }
}

impl Drop for MutatingScopeGuard {
    fn drop(&mut self) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let remove_ws = if let Some(slots) = guard.inflight_mutations.get_mut(&self.workspace_id) {
            slots.remove(&self.slot_id);
            slots.is_empty()
        } else {
            false
        };
        if remove_ws {
            guard.inflight_mutations.remove(&self.workspace_id);
        }
    }
}

#[derive(Clone)]
pub struct ApprovalGate {
    park_after: Duration,
    remind_after: Duration,
    pass_ttl: Duration,
    kill_switched: Arc<AtomicBool>,
    inner: Arc<Mutex<GateInner>>,
}

#[cfg(any(test, feature = "e2e-test-hooks"))]
fn apply_test_duration_override(var: &str, default: Duration) -> Duration {
    if let Ok(raw) = std::env::var(var) {
        if let Ok(ms) = raw.trim().parse::<u64>() {
            return Duration::from_millis(ms.max(1));
        }
    }
    default
}

#[cfg(not(any(test, feature = "e2e-test-hooks")))]
fn apply_test_duration_override(_var: &str, default: Duration) -> Duration {
    default
}

impl ApprovalGate {
    pub fn new_default() -> Self {
        Self::build_with_env(DEFAULT_PARK_AFTER, DEFAULT_REMIND_AFTER, DEFAULT_PASS_TTL)
    }

    pub fn new(park_secs: u64) -> Self {
        Self::build_with_env(
            Duration::from_secs(park_secs.max(1)),
            DEFAULT_REMIND_AFTER,
            DEFAULT_PASS_TTL,
        )
    }

    pub fn new_for_test(park_after: Duration, remind_after: Duration, pass_ttl: Duration) -> Self {
        Self {
            park_after: park_after.max(Duration::from_millis(1)),
            remind_after: remind_after.max(Duration::from_millis(1)),
            pass_ttl: pass_ttl.max(Duration::from_millis(1)),
            kill_switched: Arc::new(AtomicBool::new(false)),
            inner: Arc::new(Mutex::new(GateInner {
                pending: HashMap::new(),
                pending_order: VecDeque::new(),
                session_grants: HashSet::new(),
                trusted_workspaces: HashSet::new(),
                full_auto_workspaces: HashSet::new(),
                allowed_command_prefixes: HashMap::new(),
                binary_chunks: HashMap::new(),
                one_time_passes: HashMap::new(),
                plan_receipts: HashMap::new(),
                permission_epoch: 1,
                reminder_sink: None,
                inflight_mutations: HashMap::new(),
                next_mutation_seq: 0,
            })),
        }
    }

    fn build_with_env(park: Duration, remind: Duration, ttl: Duration) -> Self {
        let park_after = apply_test_duration_override("AXON_APPROVAL_PARK_MS", park);
        let remind_after = apply_test_duration_override("AXON_APPROVAL_REMIND_MS", remind);
        let pass_ttl = apply_test_duration_override("AXON_APPROVAL_PASS_TTL_MS", ttl);
        Self::new_for_test(park_after, remind_after, pass_ttl)
    }

    pub fn set_reminder_sink(&self, sink: ReminderSinkFn) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.reminder_sink = Some(sink);
    }

    fn maybe_emit_10m_reminder(&self, req_id: &str) {
        if self.kill_switched.load(Ordering::SeqCst) {
            return;
        }
        let payload = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let req_clone = {
                let Some(entry) = guard.pending.get_mut(req_id) else {
                    return;
                };
                if entry.reminded_10m {
                    return;
                }
                entry.reminded_10m = true;
                let _ = entry.created_at;
                entry.request.clone()
            };
            guard.reminder_sink.clone().map(|cb| (cb, req_clone))
        };
        if let Some((cb, req)) = payload {
            cb(&req);
        }
    }

    pub async fn request(
        &self,
        req: ApprovalRequest,
        sink: &(dyn Fn(&ApprovalRequest) + Send + Sync),
    ) -> ApprovalDecision {
        self.request_with_target(req, None, sink).await
    }

    pub fn enter_mutating_scope(&self, workspace_id: &str, tool_name: &str) -> MutatingScopeGuard {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut overlap = BTreeSet::new();
        if let Some(slots) = guard.inflight_mutations.get(workspace_id) {
            for tool in slots.values() {
                overlap.insert(tool.clone());
            }
        }
        guard.next_mutation_seq = guard.next_mutation_seq.saturating_add(1);
        let slot_id = guard.next_mutation_seq;
        guard
            .inflight_mutations
            .entry(workspace_id.to_string())
            .or_default()
            .insert(slot_id, tool_name.to_string());
        MutatingScopeGuard {
            inner: Arc::clone(&self.inner),
            workspace_id: workspace_id.to_string(),
            slot_id,
            overlap_tools: overlap.into_iter().collect(),
        }
    }

    pub async fn request_with_target(
        &self,
        req: ApprovalRequest,
        target_path: Option<PathBuf>,
        sink: &(dyn Fn(&ApprovalRequest) + Send + Sync),
    ) -> ApprovalDecision {
        self.request_inner(req, target_path, None, self.park_after, false, None, sink)
            .await
    }

    pub async fn request_with_target_and_scope(
        &self,
        req: ApprovalRequest,
        target_path: Option<PathBuf>,
        mutation_slot: Option<u64>,
        sink: &(dyn Fn(&ApprovalRequest) + Send + Sync),
    ) -> ApprovalDecision {
        self.request_inner(
            req,
            target_path,
            None,
            self.park_after,
            false,
            mutation_slot,
            sink,
        )
        .await
    }

    pub async fn request_no_park(
        &self,
        req: ApprovalRequest,
        timeout: Duration,
        sink: &(dyn Fn(&ApprovalRequest) + Send + Sync),
    ) -> ApprovalDecision {
        self.request_inner(
            req,
            None,
            None,
            timeout.max(Duration::from_millis(1)),
            true,
            None,
            sink,
        )
        .await
    }

    pub async fn request_plan_approval(
        &self,
        req: ApprovalRequest,
        binding: PlanApprovalBinding,
        timeout: Duration,
        sink: &(dyn Fn(&ApprovalRequest) + Send + Sync),
    ) -> ApprovalDecision {
        self.request_inner(
            req,
            None,
            Some(binding),
            timeout.max(Duration::from_millis(1)),
            true,
            None,
            sink,
        )
        .await
    }

    pub fn permission_epoch(&self) -> u64 {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.permission_epoch
    }

    pub fn bump_permission_epoch(&self) -> u64 {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.permission_epoch = guard.permission_epoch.saturating_add(1);
        guard.plan_receipts.clear();
        guard.permission_epoch
    }

    pub fn consume_plan_receipt(
        &self,
        request_id: &str,
        expected_plan_id: &str,
        expected_plan_digest: &[u8; 32],
        expected_instance_id: &str,
        expected_epoch: u64,
        now_unix_ms: i64,
    ) -> Result<PlanApprovalReceipt, PlanReceiptError> {
        if self.kill_switched.load(Ordering::SeqCst) {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.plan_receipts.clear();
            return Err(PlanReceiptError::KillSwitched);
        }
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if self.kill_switched.load(Ordering::SeqCst) {
            guard.plan_receipts.clear();
            return Err(PlanReceiptError::KillSwitched);
        }
        let Some(receipt) = guard.plan_receipts.remove(request_id) else {
            return Err(PlanReceiptError::MissingOrAlreadyConsumed);
        };
        if now_unix_ms > receipt.expires_at_unix_ms {
            return Err(PlanReceiptError::Expired);
        }
        if receipt.permission_epoch != guard.permission_epoch {
            return Err(PlanReceiptError::PermissionEpochStale);
        }
        if receipt.plan_id != expected_plan_id {
            return Err(PlanReceiptError::PlanMismatch);
        }
        {
            use subtle::ConstantTimeEq;
            if !bool::from(receipt.plan_digest.ct_eq(expected_plan_digest)) {
                return Err(PlanReceiptError::DigestMismatch);
            }
        }
        if receipt.instance_id != expected_instance_id {
            return Err(PlanReceiptError::InstanceMismatch);
        }
        if receipt.epoch != expected_epoch {
            return Err(PlanReceiptError::EpochMismatch);
        }
        Ok(receipt)
    }

    async fn request_inner(
        &self,
        mut req: ApprovalRequest,
        target_path: Option<PathBuf>,
        plan_binding: Option<PlanApprovalBinding>,
        wait_timeout: Duration,
        force_no_park: bool,
        exclude_mutation_slot: Option<u64>,
        sink: &(dyn Fn(&ApprovalRequest) + Send + Sync),
    ) -> ApprovalDecision {
        if self.kill_switched.load(Ordering::SeqCst) {
            return ApprovalDecision::KillSwitched;
        }

        if let Some(ref fp) = req.fingerprint {
            if validate_tool_name(&fp.tool_name).is_err() {
                return ApprovalDecision::Denied;
            }
        }
        if let Some(ref tp) = target_path {
            if validate_path_input(&tp.to_string_lossy()).is_err() {
                return ApprovalDecision::Denied;
            }
        }
        if req
            .verified_facts
            .files_preview
            .iter()
            .any(|p| validate_path_input(p).is_err())
        {
            return ApprovalDecision::Denied;
        }
        let raw_cmd_invalid = matches!(req.kind, ApprovalKind::Command(_))
            && req
                .verified_facts
                .raw_command
                .as_deref()
                .is_some_and(|c| CmdGuard::validate_command_and_encoded(c).is_err());
        if matches!(req.kind, ApprovalKind::Command(_))
            && req
                .editable_command
                .as_deref()
                .is_some_and(|c| CmdGuard::validate_command_and_encoded(c).is_err())
        {
            return ApprovalDecision::Denied;
        }

        let has_plan_binding = plan_binding.is_some();
        let hard_redline = has_plan_binding
            || Self::is_hard_redline(&req.kind, target_path.as_deref())
            || Self::is_hard_redline_request(&req);
        let abs_redline = has_plan_binding
            || raw_cmd_invalid
            || Self::is_absolute_redline(
                &req.kind,
                target_path.as_deref(),
                &req.verified_facts,
            )
            || Self::is_absolute_redline_request(&req);
        let no_park = force_no_park || has_plan_binding || matches!(req.kind, ApprovalKind::OAuthPairing);
        if hard_redline || abs_redline {
            req.allow_session_grant = false;
            req.allow_similar_prefix = None;
        }
        if has_plan_binding {
            req.fingerprint = None;
            req.verified_facts.risk_level = RiskLevel::Red;
        }
        if abs_redline
            && matches!(
                req.kind,
                ApprovalKind::FileWrite
                    | ApprovalKind::Delete
                    | ApprovalKind::Move
                    | ApprovalKind::ScriptWrite
                    | ApprovalKind::BinaryWrite { .. }
            )
        {
            req.verified_facts.risk_level = RiskLevel::Red;
        }
        if matches!(
            req.kind,
            ApprovalKind::OAuthPairing | ApprovalKind::WindowScreenshot
        ) {
            req.fingerprint = None;
        }
        if !hard_redline && matches!(req.kind, ApprovalKind::Command(RiskLevel::Yellow)) {
            req.allow_similar_prefix = extract_safe_command_prefix_from_facts(&req.verified_facts);
        } else if !matches!(req.kind, ApprovalKind::Command(RiskLevel::Yellow)) {
            req.allow_similar_prefix = None;
        }

        let (tx, rx) = oneshot::channel();
        let (wait_id, is_new_entry) = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if self.kill_switched.load(Ordering::SeqCst) {
                return ApprovalDecision::KillSwitched;
            }

            let now = Instant::now();
            guard.one_time_passes.retain(|_, p| p.expires_at > now);

            if !hard_redline && !abs_redline {
                if let Some(ref fp) = req.fingerprint {
                    if let Some(pass) = guard.one_time_passes.remove(fp) {
                        if let Some(edited) = pass.edited_command {
                            return ApprovalDecision::ApprovedEdited {
                                edited_command: edited,
                            };
                        }
                        if matches!(req.kind, ApprovalKind::BinaryWrite { .. }) {
                            let tok = generate_mcp_token_192bit();
                            if let Some(ref p) = target_path {
                                let key = (req.workspace_id.clone(), normalize_key_path(p));
                                guard.binary_chunks.insert(key, tok.clone());
                            }
                            return ApprovalDecision::ApprovedSession {
                                chunk_token: Some(tok),
                            };
                        }
                        return ApprovalDecision::ApprovedOnce;
                    }
                }
            }

            let ws_full_auto = !abs_redline && guard.full_auto_workspaces.contains(&req.workspace_id);
            if ws_full_auto {
                let chunk_token = if matches!(req.kind, ApprovalKind::BinaryWrite { .. }) {
                    let tok = generate_mcp_token_192bit();
                    if let Some(ref p) = target_path {
                        let key = (req.workspace_id.clone(), normalize_key_path(p));
                        guard.binary_chunks.insert(key, tok.clone());
                    }
                    Some(tok)
                } else {
                    None
                };
                return ApprovalDecision::ApprovedSession { chunk_token };
            }

            let concurrent_tools: Vec<String> = if req.kind.is_mutating() && !ws_full_auto {
                let mut found = BTreeSet::new();
                if let Some(slots) = guard.inflight_mutations.get(&req.workspace_id) {
                    for (slot, tool) in slots {
                        if Some(*slot) != exclude_mutation_slot {
                            found.insert(tool.clone());
                        }
                    }
                }
                found.into_iter().collect()
            } else {
                Vec::new()
            };
            let concurrent_escalation = !concurrent_tools.is_empty();
            if concurrent_escalation {
                req.allow_session_grant = false;
                req.allow_similar_prefix = None;
                let note = format!(
                    "{}（进行中：{}）",
                    CONCURRENT_MUTATION_WARNING,
                    concurrent_tools.join(", ")
                );
                if req.verified_facts.risk_reason.trim().is_empty() {
                    req.verified_facts.risk_reason = note;
                } else if !req
                    .verified_facts
                    .risk_reason
                    .contains(CONCURRENT_MUTATION_WARNING)
                {
                    req.verified_facts.risk_reason =
                        format!("{} · {}", note, req.verified_facts.risk_reason);
                }
            }

            let blocked_by_interpreter = is_interpreter_or_high_risk_launcher(&req);
            let ws_trusted = !hard_redline
                && !abs_redline
                && !blocked_by_interpreter
                && !concurrent_escalation
                && guard.trusted_workspaces.contains(&req.workspace_id);
            let kind_granted = !hard_redline
                && !abs_redline
                && !blocked_by_interpreter
                && !concurrent_escalation
                && Self::session_grant_key(&req.workspace_id, &req.kind)
                    .is_some_and(|k| guard.session_grants.contains(&k));
            let prefix_granted = !hard_redline
                && !abs_redline
                && !concurrent_escalation
                && matches!(req.kind, ApprovalKind::Command(RiskLevel::Yellow))
                && req.allow_similar_prefix.as_ref().is_some_and(|pfx| {
                    guard
                        .allowed_command_prefixes
                        .get(&req.workspace_id)
                        .is_some_and(|set| set.contains(pfx))
                });
            if ws_trusted || kind_granted || prefix_granted {
                let chunk_token = if matches!(req.kind, ApprovalKind::BinaryWrite { .. }) {
                    let tok = generate_mcp_token_192bit();
                    if let Some(ref p) = target_path {
                        let key = (req.workspace_id.clone(), normalize_key_path(p));
                        guard.binary_chunks.insert(key, tok.clone());
                    }
                    Some(tok)
                } else {
                    None
                };
                return ApprovalDecision::ApprovedSession { chunk_token };
            }

            let existing_id = if no_park || abs_redline {
                None
            } else {
                req.fingerprint.as_ref().and_then(|fp| {
                    guard
                        .pending
                        .iter()
                        .find(|(_, e)| {
                            e.fingerprint_matches(fp)
                                && (!matches!(req.kind, ApprovalKind::PhoneSensitive(_)) || e.parked)
                        })
                        .map(|(id, _)| id.clone())
                })
            };

            if let Some(eid) = existing_id {
                if let Some(entry) = guard.pending.get_mut(&eid) {
                    entry.txs.push(tx);
                    entry.parked = false;
                }
                (eid, false)
            } else {
                let new_id = req.id.clone();
                guard.pending_order.push_back(new_id.clone());
                guard.pending.insert(
                    new_id.clone(),
                    PendingEntry {
                        request: req.clone(),
                        workspace_id: req.workspace_id.clone(),
                        kind: req.kind.clone(),
                        allow_session_grant: req.allow_session_grant,
                        target_path,
                        plan_binding,
                        txs: vec![tx],
                        created_at: now,
                        parked: false,
                        reminded_10m: false,
                    },
                );
                (new_id, true)
            }
        };

        if is_new_entry {
            sink(&req);
            if !no_park && tokio::runtime::Handle::try_current().is_ok() {
                let gate_rem = self.clone();
                let req_id_rem = wait_id.clone();
                let remind_after = self.remind_after;
                tokio::spawn(async move {
                    tokio::time::sleep(remind_after).await;
                    gate_rem.maybe_emit_10m_reminder(&req_id_rem);
                });
            }
        }

        let wait_res = tokio::time::timeout(wait_timeout, rx).await;
        match wait_res {
            Ok(Ok(decision)) => decision,
            Ok(Err(_)) => ApprovalDecision::Denied,
            Err(_) => {
                let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                if no_park {
                    guard.pending_order.retain(|id| id != &wait_id);
                    guard.pending.remove(&wait_id);
                    return ApprovalDecision::Denied;
                }
                if let Some(entry) = guard.pending.get_mut(&wait_id) {
                    entry.txs.retain(|tx| !tx.is_closed());
                    if entry.txs.is_empty() {
                        entry.parked = true;
                    }
                }
                ApprovalDecision::ParkedRetry
            }
        }
    }

    pub fn resolve(&self, id: &str, approved: bool, remember_session: bool) -> bool {
        self.resolve_with_options(id, approved, remember_session, false, None)
    }

    /// Resolves a pending approval, optionally applying a user-edited command
    /// (modeled on `langchain-ai/deepagents` human-in-the-loop approve/edit/reject).
    /// Edited commands NEVER grant a session whitelist to preserve strict security boundaries.
    pub fn resolve_with_edit(
        &self,
        id: &str,
        approved: bool,
        remember_session: bool,
        edited_command: Option<String>,
    ) -> bool {
        self.resolve_with_options(id, approved, remember_session, false, edited_command)
    }

    /// Resolves a pending approval with optional per-kind session grant or workspace-wide
    /// session trust (modeled on Claude Code / Codex / DeepAgents "approve once for workspace").
    /// Hard redlines (`Command(Red)` & `ScriptWrite`) and edited commands are never auto-trusted.
    pub fn resolve_with_options(
        &self,
        id: &str,
        approved: bool,
        remember_session: bool,
        trust_workspace: bool,
        edited_command: Option<String>,
    ) -> bool {
        self.resolve_with_prefix(
            id,
            approved,
            remember_session,
            trust_workspace,
            None,
            edited_command,
        )
    }

    pub fn reject_pending_by_id(&self, id: &str) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.pending_order.retain(|item| item != id);
        let Some(mut entry) = guard.pending.remove(id) else {
            return false;
        };
        for tx in entry.txs.drain(..) {
            let _ = tx.send(ApprovalDecision::Denied);
        }
        true
    }

    /// Resolves a pending approval with optional per-kind session grant, workspace-wide
    /// trust (non-command files/deletes/moves), or safe two-word command prefix grant.
    /// Hard redlines, interpreters/high-risk launchers, and edited commands are never whitelisted.
    pub fn resolve_with_prefix(
        &self,
        id: &str,
        approved: bool,
        remember_session: bool,
        trust_workspace: bool,
        allow_similar_prefix: Option<String>,
        edited_command: Option<String>,
    ) -> bool {
        self.resolve_with_prefix_checked(
            id,
            approved,
            remember_session,
            trust_workspace,
            allow_similar_prefix,
            edited_command,
        )
        .unwrap_or(false)
    }

    pub fn resolve_with_prefix_checked(
        &self,
        id: &str,
        approved: bool,
        remember_session: bool,
        trust_workspace: bool,
        allow_similar_prefix: Option<String>,
        edited_command: Option<String>,
    ) -> Result<bool, ApprovalInputError> {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.pending_order.retain(|item| item != id);
        let Some(mut entry) = guard.pending.remove(id) else {
            return Ok(false);
        };

        if self.kill_switched.load(Ordering::SeqCst) {
            for tx in entry.txs.drain(..) {
                let _ = tx.send(ApprovalDecision::KillSwitched);
            }
            return Ok(true);
        }

        if approved {
            if let Some(ref raw_edit) = edited_command {
                if let Err(err) = CmdGuard::validate_command_and_encoded(raw_edit) {
                    for tx in entry.txs.drain(..) {
                        let _ = tx.send(ApprovalDecision::Denied);
                    }
                    return Err(err);
                }
                if !matches!(entry.kind, ApprovalKind::Command(_)) && !raw_edit.trim().is_empty() {
                    for tx in entry.txs.drain(..) {
                        let _ = tx.send(ApprovalDecision::Denied);
                    }
                    return Err(ApprovalInputError::Empty {
                        field: ApprovalFieldKind::Command,
                    });
                }
            }
        }

        let cleaned_edit = edited_command
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if approved {
            if let Some(ref cmd) = cleaned_edit {
                if let Err(err) = CmdGuard::validate_command_and_encoded(cmd) {
                    for tx in entry.txs.drain(..) {
                        let _ = tx.send(ApprovalDecision::Denied);
                    }
                    return Err(err);
                }
            } else if matches!(entry.kind, ApprovalKind::Command(_)) {
                if let Some(raw_cmd) = entry
                    .request
                    .editable_command
                    .as_deref()
                    .or(entry.request.verified_facts.raw_command.as_deref())
                {
                    if let Err(err) = CmdGuard::validate_command_and_encoded(raw_cmd) {
                        for tx in entry.txs.drain(..) {
                            let _ = tx.send(ApprovalDecision::Denied);
                        }
                        return Err(err);
                    }
                }
            }
        }
        let never_auto = entry.plan_binding.is_some()
            || Self::is_hard_redline(&entry.kind, entry.target_path.as_deref())
            || Self::is_hard_redline_request(&entry.request)
            || Self::is_absolute_redline(
                &entry.kind,
                entry.target_path.as_deref(),
                &entry.request.verified_facts,
            )
            || Self::is_absolute_redline_request(&entry.request);

        let mut cascade_ws: Option<String> = None;
        let decision = if !approved {
            ApprovalDecision::Denied
        } else if entry.plan_binding.is_some() && cleaned_edit.is_some() {
            for tx in entry.txs.drain(..) {
                let _ = tx.send(ApprovalDecision::Denied);
            }
            return Err(ApprovalInputError::Empty {
                field: ApprovalFieldKind::Command,
            });
        } else if let Some(binding) = entry.plan_binding.as_ref() {
            if current_unix_ms_i64() > binding.expires_at_unix_ms {
                ApprovalDecision::Denied
            } else {
                let receipt = PlanApprovalReceipt {
                    plan_id: binding.plan_id.clone(),
                    request_id: id.to_string(),
                    plan_digest: binding.plan_digest,
                    instance_id: binding.instance_id.clone(),
                    epoch: binding.epoch,
                    permission_epoch: guard.permission_epoch,
                    expires_at_unix_ms: binding.expires_at_unix_ms,
                };
                guard.plan_receipts.insert(id.to_string(), receipt);
                ApprovalDecision::ApprovedOnce
            }
        } else if let (ApprovalKind::Command(_), Some(cmd)) = (&entry.kind, cleaned_edit) {
            // Edited commands NEVER grant workspace trust, session grants, or prefix allowlists.
            ApprovalDecision::ApprovedEdited {
                edited_command: cmd,
            }
        } else {
            let requested_prefix = allow_similar_prefix
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let verified_prefix = if requested_prefix.is_some()
                && !never_auto
                && matches!(entry.kind, ApprovalKind::Command(RiskLevel::Yellow))
            {
                // Strictly derive from backend-verified raw_command; NEVER from editable_command or caller string.
                extract_safe_command_prefix_from_facts(&entry.request.verified_facts)
            } else {
                None
            };
            let blocked_by_interpreter = is_interpreter_or_high_risk_launcher(&entry.request);
            // Defense-in-depth: allow_similar_prefix resolutions must NEVER insert YellowCommand into session_grants,
            // even if a caller passes `remember_session = true`.
            let allow_similar_only = requested_prefix.is_some() || verified_prefix.is_some();
            let can_remember = remember_session
                && entry.allow_session_grant
                && !never_auto
                && !blocked_by_interpreter
                && !(allow_similar_only && matches!(entry.kind, ApprovalKind::Command(_)));
            // Command popups never fall back to whole-workspace trust.
            let can_trust_ws = trust_workspace
                && !Self::is_never_auto_trusted(&entry.kind)
                && !never_auto
                && !matches!(entry.kind, ApprovalKind::Command(_));

            if can_trust_ws {
                guard.trusted_workspaces.insert(entry.workspace_id.clone());
                cascade_ws = Some(entry.workspace_id.clone());
            }
            if let Some(ref safe_pfx) = verified_prefix {
                guard
                    .allowed_command_prefixes
                    .entry(entry.workspace_id.clone())
                    .or_default()
                    .insert(safe_pfx.clone());
                cascade_ws = Some(entry.workspace_id.clone());
            }

            match &entry.kind {
                ApprovalKind::BinaryWrite { .. } if !never_auto => {
                    if can_remember {
                        if let Some(gk) = Self::session_grant_key(&entry.workspace_id, &entry.kind) {
                            guard.session_grants.insert(gk);
                            cascade_ws = Some(entry.workspace_id.clone());
                        }
                    }
                    let tok = generate_mcp_token_192bit();
                    if let Some(ref p) = entry.target_path {
                        let key = (entry.workspace_id.clone(), normalize_key_path(p));
                        guard.binary_chunks.insert(key, tok.clone());
                    }
                    ApprovalDecision::ApprovedSession {
                        chunk_token: Some(tok),
                    }
                }
                _ if can_trust_ws || can_remember || verified_prefix.is_some() => {
                    if can_remember && verified_prefix.is_none() {
                        if let Some(gk) = Self::session_grant_key(&entry.workspace_id, &entry.kind) {
                            guard.session_grants.insert(gk);
                        }
                    }
                    cascade_ws = Some(entry.workspace_id.clone());
                    ApprovalDecision::ApprovedSession { chunk_token: None }
                }
                _ => ApprovalDecision::ApprovedOnce,
            }
        };

        let mut delivered_any = false;
        for tx in entry.txs.drain(..) {
            if tx.send(decision.clone()).is_ok() {
                delivered_any = true;
            }
        }
        let send_failed_or_parked = !delivered_any;
        if approved && !never_auto && (entry.parked || send_failed_or_parked) {
            if let Some(fp) = entry.request.fingerprint.clone() {
                let edited_cmd = match &decision {
                    ApprovalDecision::ApprovedEdited { edited_command } => {
                        Some(edited_command.clone())
                    }
                    _ => None,
                };
                guard.one_time_passes.insert(
                    fp,
                    OneTimePass {
                        expires_at: Instant::now() + self.pass_ttl,
                        edited_command: edited_cmd,
                    },
                );
            }
        }

        if let Some(ws_id) = cascade_ws {
            Self::drain_auto_approved_pending(&mut guard, &ws_id);
        }
        Ok(true)
    }

    /// Resolves a pending approval with one-click workspace `full_auto` grant,
    /// enabling silent auto-approval for all non-absolute-redline requests in that workspace
    /// and draining queued non-redline items. Rejects absolute redlines cleanly.
    pub fn resolve_with_full_auto(&self, id: &str, approved: bool) -> bool {
        if !approved {
            return self.resolve_with_prefix(id, false, false, false, None, None);
        }
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry_ref) = guard.pending.get(id) else {
            return false;
        };
        if entry_ref.plan_binding.is_some()
            || Self::is_absolute_redline(
                &entry_ref.kind,
                entry_ref.target_path.as_deref(),
                &entry_ref.request.verified_facts,
            )
            || Self::is_absolute_redline_request(&entry_ref.request)
        {
            return false;
        }
        guard.pending_order.retain(|item| item != id);
        let Some(mut entry) = guard.pending.remove(id) else {
            return false;
        };

        if self.kill_switched.load(Ordering::SeqCst) {
            for tx in entry.txs.drain(..) {
                let _ = tx.send(ApprovalDecision::KillSwitched);
            }
            return true;
        }

        let ws_id = entry.workspace_id.clone();
        guard.full_auto_workspaces.insert(ws_id.clone());
        guard.trusted_workspaces.insert(ws_id.clone());

        let chunk_token = if matches!(entry.kind, ApprovalKind::BinaryWrite { .. })
            && !Self::is_hard_redline(&entry.kind, entry.target_path.as_deref())
            && !entry
                .target_path
                .as_deref()
                .is_some_and(Self::protected_binary_path)
        {
            let tok = generate_mcp_token_192bit();
            if let Some(ref p) = entry.target_path {
                let key = (ws_id.clone(), normalize_key_path(p));
                guard.binary_chunks.insert(key, tok.clone());
            }
            Some(tok)
        } else {
            None
        };
        let decision = ApprovalDecision::ApprovedSession { chunk_token };
        let mut delivered_any = false;
        for tx in entry.txs.drain(..) {
            if tx.send(decision.clone()).is_ok() {
                delivered_any = true;
            }
        }
        if entry.parked || !delivered_any {
            if let Some(fp) = entry.request.fingerprint.clone() {
                guard.one_time_passes.insert(
                    fp,
                    OneTimePass {
                        expires_at: Instant::now() + self.pass_ttl,
                        edited_command: None,
                    },
                );
            }
        }

        Self::drain_auto_approved_pending(&mut guard, &ws_id);
        true
    }

    pub fn set_workspace_full_auto(&self, workspace_id: &str, enabled: bool) {
        if workspace_id.is_empty() {
            return;
        }
        if enabled {
            if self.kill_switched.load(Ordering::SeqCst) {
                return;
            }
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.full_auto_workspaces.insert(workspace_id.to_string());
            guard.trusted_workspaces.insert(workspace_id.to_string());
            Self::drain_auto_approved_pending(&mut guard, workspace_id);
        } else {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.full_auto_workspaces.remove(workspace_id);
        }
    }

    pub fn is_workspace_full_auto(&self, workspace_id: &str) -> bool {
        if self.kill_switched.load(Ordering::SeqCst) {
            return false;
        }
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.full_auto_workspaces.contains(workspace_id)
    }

    pub fn trust_workspace(&self, workspace_id: &str) {
        if self.kill_switched.load(Ordering::SeqCst) || workspace_id.is_empty() {
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.trusted_workspaces.insert(workspace_id.to_string());
        Self::drain_auto_approved_pending(&mut guard, workspace_id);
    }

    pub fn revoke_workspace_trust(&self, workspace_id: &str) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.trusted_workspaces.remove(workspace_id);
        guard.full_auto_workspaces.remove(workspace_id);
        guard.session_grants.retain(|k| match k {
            SessionGrantKey::FileWrite(ws)
            | SessionGrantKey::Move(ws)
            | SessionGrantKey::Delete(ws)
            | SessionGrantKey::BinaryWrite(ws)
            | SessionGrantKey::YellowCommand(ws) => ws != workspace_id,
        });
        guard.permission_epoch = guard.permission_epoch.saturating_add(1);
        guard.plan_receipts.clear();
    }

    pub fn is_workspace_trusted(&self, workspace_id: &str) -> bool {
        if self.kill_switched.load(Ordering::SeqCst) {
            return false;
        }
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.trusted_workspaces.contains(workspace_id)
    }

    pub fn sync_workspace_policies(
        &self,
        policies: &HashMap<String, crate::config::WorkspaceSafetyPolicy>,
    ) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.trusted_workspaces.clear();
        guard.full_auto_workspaces.clear();
        guard.allowed_command_prefixes.clear();
        if self.kill_switched.load(Ordering::SeqCst) {
            return;
        }
        let mut changed_ws = Vec::new();
        for (ws_id, pol) in policies {
            if pol.read_only {
                continue;
            }
            if pol.full_auto {
                guard.full_auto_workspaces.insert(ws_id.clone());
                guard.trusted_workspaces.insert(ws_id.clone());
                changed_ws.push(ws_id.clone());
            } else if pol.trusted_auto_approve {
                guard.trusted_workspaces.insert(ws_id.clone());
                changed_ws.push(ws_id.clone());
            }
            let safe_set: HashSet<String> = pol
                .allowed_command_prefixes
                .iter()
                .filter_map(|raw| extract_safe_command_prefix(raw))
                .collect();
            if !safe_set.is_empty() {
                guard.allowed_command_prefixes.insert(ws_id.clone(), safe_set);
                changed_ws.push(ws_id.clone());
            }
        }
        for ws_id in changed_ws {
            Self::drain_auto_approved_pending(&mut guard, &ws_id);
        }
    }

    pub fn revoke_command_prefix(&self, ws_id: &str, prefix: &str) -> bool {
        let norm = extract_safe_command_prefix(prefix)
            .unwrap_or_else(|| prefix.trim().to_ascii_lowercase());
        if norm.is_empty() {
            return false;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let Some(set) = guard.allowed_command_prefixes.get_mut(ws_id) else {
            return false;
        };
        let removed = set.remove(&norm);
        if set.is_empty() {
            guard.allowed_command_prefixes.remove(ws_id);
        }
        removed
    }

    pub fn list_allowed_command_prefixes(&self, ws_id: &str) -> Vec<String> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut list: Vec<String> = guard
            .allowed_command_prefixes
            .get(ws_id)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        list.sort();
        list
    }

    fn drain_auto_approved_pending(guard: &mut GateInner, workspace_id: &str) {
        let ws_full_auto = guard.full_auto_workspaces.contains(workspace_id);
        let ws_trusted = guard.trusted_workspaces.contains(workspace_id);
        let ready_ids: Vec<String> = guard
            .pending
            .iter()
            .filter_map(|(id, entry)| {
                if entry.workspace_id != workspace_id || entry.plan_binding.is_some() {
                    return None;
                }
                let abs_redline = Self::is_absolute_redline(
                    &entry.kind,
                    entry.target_path.as_deref(),
                    &entry.request.verified_facts,
                ) || Self::is_absolute_redline_request(&entry.request);
                if ws_full_auto {
                    return (!abs_redline).then(|| id.clone());
                }
                if abs_redline
                    || Self::is_hard_redline(&entry.kind, entry.target_path.as_deref())
                    || Self::is_hard_redline_request(&entry.request)
                {
                    return None;
                }
                let blocked_by_interpreter = is_interpreter_or_high_risk_launcher(&entry.request);
                let prefix_ok = matches!(entry.kind, ApprovalKind::Command(RiskLevel::Yellow))
                    && entry.request.allow_similar_prefix.as_ref().is_some_and(|pfx| {
                        guard
                            .allowed_command_prefixes
                            .get(&entry.workspace_id)
                            .is_some_and(|set| set.contains(pfx))
                    });
                let granted = (!blocked_by_interpreter
                    && (ws_trusted
                        || (!Self::is_never_auto_trusted(&entry.kind)
                            && Self::session_grant_key(&entry.workspace_id, &entry.kind)
                                .is_some_and(|k| guard.session_grants.contains(&k)))))
                    || prefix_ok;
                granted.then(|| id.clone())
            })
            .collect();

        for id in ready_ids {
            guard.pending_order.retain(|item| item != &id);
            if let Some(mut entry) = guard.pending.remove(&id) {
                let chunk_token = if matches!(entry.kind, ApprovalKind::BinaryWrite { .. })
                    && !Self::is_hard_redline(&entry.kind, entry.target_path.as_deref())
                    && !entry
                        .target_path
                        .as_deref()
                        .is_some_and(Self::protected_binary_path)
                {
                    let tok = generate_mcp_token_192bit();
                    if let Some(ref p) = entry.target_path {
                        let key = (entry.workspace_id.clone(), normalize_key_path(p));
                        guard.binary_chunks.insert(key, tok.clone());
                    }
                    Some(tok)
                } else {
                    None
                };
                for tx in entry.txs.drain(..) {
                    let _ = tx.send(ApprovalDecision::ApprovedSession {
                        chunk_token: chunk_token.clone(),
                    });
                }
            }
        }
    }

    pub fn try_issue_binary_chunk_token(&self, workspace_id: &str, target: &Path) -> Option<String> {
        if Self::protected_binary_path(target) || self.kill_switched.load(Ordering::SeqCst) {
            return None;
        }
        let tok = generate_mcp_token_192bit();
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .binary_chunks
            .insert((workspace_id.to_string(), normalize_key_path(target)), tok.clone());
        Some(tok)
    }

    pub fn issue_binary_chunk_token(&self, workspace_id: &str, target: &Path) -> String {
        self.try_issue_binary_chunk_token(workspace_id, target)
            .unwrap_or_default()
    }

    pub fn verify_and_consume_binary_chunk(
        &self,
        workspace_id: &str,
        target: &Path,
        chunk_token: &str,
    ) -> bool {
        if Self::protected_binary_path(target)
            || crate::security::write_policy::is_single_approval_or_blocked_path(target, false)
            || self.kill_switched.load(Ordering::SeqCst)
            || chunk_token.is_empty()
        {
            return false;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let key = (workspace_id.to_string(), normalize_key_path(target));
        let matched = match guard.binary_chunks.get(&key) {
            Some(expected) => {
                use subtle::ConstantTimeEq;
                expected.as_bytes().len() == chunk_token.as_bytes().len()
                    && bool::from(expected.as_bytes().ct_eq(chunk_token.as_bytes()))
            }
            None => false,
        };
        if matched {
            guard.binary_chunks.remove(&key);
        }
        matched
    }

    pub fn clear_session_whitelist(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.session_grants.clear();
        guard.trusted_workspaces.clear();
        guard.full_auto_workspaces.clear();
        guard.allowed_command_prefixes.clear();
        guard.binary_chunks.clear();
        guard.one_time_passes.clear();
        guard.plan_receipts.clear();
        guard.permission_epoch = guard.permission_epoch.saturating_add(1);
    }

    pub fn trigger_kill_switch(&self) {
        self.kill_switched.store(true, Ordering::SeqCst);
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.session_grants.clear();
        guard.trusted_workspaces.clear();
        guard.full_auto_workspaces.clear();
        guard.allowed_command_prefixes.clear();
        guard.binary_chunks.clear();
        guard.one_time_passes.clear();
        guard.plan_receipts.clear();
        guard.permission_epoch = guard.permission_epoch.saturating_add(1);
        guard.pending_order.clear();
        let drained: Vec<_> = guard.pending.drain().collect();
        for (_, mut entry) in drained {
            for tx in entry.txs.drain(..) {
                let _ = tx.send(ApprovalDecision::KillSwitched);
            }
        }
    }

    pub fn release_kill_switch(&self) {
        self.kill_switched.store(false, Ordering::SeqCst);
    }

    pub fn is_kill_switched(&self) -> bool {
        self.kill_switched.load(Ordering::SeqCst)
    }

    pub fn pending_count(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.pending.len()
    }

    pub fn list_pending_requests(&self) -> Vec<ApprovalRequest> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut out = Vec::with_capacity(guard.pending.len());
        let mut seen = HashSet::new();
        for id in &guard.pending_order {
            if let Some(entry) = guard.pending.get(id) {
                if seen.insert(id.clone()) {
                    out.push(entry.request.clone());
                }
            }
        }
        for (id, entry) in &guard.pending {
            if seen.insert(id.clone()) {
                out.push(entry.request.clone());
            }
        }
        out
    }

    pub fn next_pending_request(&self) -> Option<ApprovalRequest> {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        while let Some(front_id) = guard.pending_order.front() {
            if let Some(entry) = guard.pending.get(front_id) {
                return Some(entry.request.clone());
            }
            guard.pending_order.pop_front();
        }
        guard.pending.values().next().map(|e| e.request.clone())
    }

    pub fn deny_pending_for_workspace(&self, ws_id: &str) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let target_ids: Vec<String> = guard
            .pending
            .iter()
            .filter_map(|(id, entry)| (entry.workspace_id == ws_id).then(|| id.clone()))
            .collect();
        let mut count = 0usize;
        for id in target_ids {
            guard.pending_order.retain(|x| x != &id);
            if let Some(mut entry) = guard.pending.remove(&id) {
                count += 1;
                for tx in entry.txs.drain(..) {
                    let _ = tx.send(ApprovalDecision::Denied);
                }
            }
        }
        count
    }

    pub fn deny_all_pending(&self) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.plan_receipts.clear();
        guard.permission_epoch = guard.permission_epoch.saturating_add(1);
        guard.pending_order.clear();
        let drained: Vec<_> = guard.pending.drain().collect();
        let count = drained.len();
        for (_, mut entry) in drained {
            for tx in entry.txs.drain(..) {
                let _ = tx.send(ApprovalDecision::Denied);
            }
        }
        count
    }

    pub fn deny_all_and_clear_passes(&self) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.one_time_passes.clear();
        guard.plan_receipts.clear();
        guard.permission_epoch = guard.permission_epoch.saturating_add(1);
        guard.pending_order.clear();
        let drained: Vec<_> = guard.pending.drain().collect();
        let count = drained.len();
        for (_, mut entry) in drained {
            for tx in entry.txs.drain(..) {
                let _ = tx.send(ApprovalDecision::Denied);
            }
        }
        count
    }

    /// Used by `WindowEvent::CloseRequested` on the `"approve"` window:
    /// only rejects pending items and clears `one_time_passes` if at least one
    /// approval is still unresolved; when the queue is already empty (e.g.
    /// after approving the last item), already-issued passes stay intact.
    pub fn deny_all_and_clear_passes_if_pending(&self) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.pending.is_empty() {
            return 0;
        }
        guard.one_time_passes.clear();
        guard.plan_receipts.clear();
        guard.permission_epoch = guard.permission_epoch.saturating_add(1);
        guard.pending_order.clear();
        let drained: Vec<_> = guard.pending.drain().collect();
        let count = drained.len();
        for (_, mut entry) in drained {
            for tx in entry.txs.drain(..) {
                let _ = tx.send(ApprovalDecision::Denied);
            }
        }
        count
    }

    fn is_never_auto_trusted(kind: &ApprovalKind) -> bool {
        matches!(
            kind,
            ApprovalKind::Command(RiskLevel::Red)
                | ApprovalKind::ScriptWrite
                | ApprovalKind::PhoneSensitive(_)
                | ApprovalKind::OAuthPairing
                | ApprovalKind::WindowScreenshot
        )
    }

    pub(crate) fn protected_binary_path(path: &Path) -> bool {
        use crate::security::path_guard::PathGuard;
        PathGuard::is_executable_script_or_hook(path)
            || PathGuard::lexical_segments(path)
                .iter()
                .any(|part| part == ".axon" || part == ".lingo")
            || crate::security::write_policy::is_single_approval_or_blocked_path(path, false)
    }

    pub(crate) fn is_axon_or_git_hook_path(path: &Path) -> bool {
        use crate::security::path_guard::PathGuard;
        PathGuard::is_git_hook(path)
            || PathGuard::is_git_dir_or_subpath(path)
            || PathGuard::lexical_segments(path)
                .iter()
                .any(|part| part == ".axon" || part == ".lingo")
    }

    fn is_single_approval_or_blocked_path_for_kind(kind: &ApprovalKind, path: &Path) -> bool {
        Self::is_axon_or_git_hook_path(path)
            || crate::security::write_policy::is_single_approval_or_blocked_path(
                path,
                matches!(kind, ApprovalKind::Delete),
            )
    }

    fn detail_line_hits_redline(kind: &ApprovalKind, line: &str) -> bool {
        if matches!(kind, ApprovalKind::Move) {
            if let Some((src, dst)) = line.split_once(" -> ") {
                let src_p = Path::new(src.trim());
                let dst_p = Path::new(dst.trim());
                return Self::is_axon_or_git_hook_path(src_p)
                    || Self::is_axon_or_git_hook_path(dst_p)
                    || crate::security::write_policy::is_single_approval_or_blocked_path(src_p, true)
                    || crate::security::write_policy::is_single_approval_or_blocked_path(dst_p, false);
            }
        }
        Self::is_single_approval_or_blocked_path_for_kind(kind, Path::new(line))
    }

    pub fn is_absolute_redline(
        kind: &ApprovalKind,
        target_path: Option<&Path>,
        verified_facts: &VerifiedApprovalFacts,
    ) -> bool {
        match kind {
            ApprovalKind::Command(RiskLevel::Red)
            | ApprovalKind::OAuthPairing
            | ApprovalKind::PhoneSensitive(_)
            | ApprovalKind::WindowScreenshot => true,
            ApprovalKind::Command(_) => verified_facts
                .raw_command
                .as_deref()
                .is_some_and(|c| CmdGuard::validate_command_and_encoded(c).is_err()),
            ApprovalKind::FileWrite
            | ApprovalKind::Delete
            | ApprovalKind::Move
            | ApprovalKind::ScriptWrite
            | ApprovalKind::BinaryWrite { .. } => {
                let preview_is_delete = matches!(kind, ApprovalKind::Delete | ApprovalKind::Move);
                verified_facts.risk_level == RiskLevel::Red
                    || target_path.is_some_and(|p| Self::is_single_approval_or_blocked_path_for_kind(kind, p))
                    || verified_facts.files_preview.iter().any(|f| {
                        let fp = Path::new(f);
                        Self::is_axon_or_git_hook_path(fp)
                            || crate::security::write_policy::is_single_approval_or_blocked_path(
                                fp,
                                preview_is_delete,
                            )
                    })
            }
        }
    }

    pub fn is_absolute_redline_request(req: &ApprovalRequest) -> bool {
        let detail_hit = req
            .detail
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .any(|l| Self::detail_line_hits_redline(&req.kind, l));
        Self::is_absolute_redline(&req.kind, None, &req.verified_facts)
            || (!matches!(req.kind, ApprovalKind::Command(_)) && detail_hit)
    }

    fn is_hard_redline(kind: &ApprovalKind, target_path: Option<&Path>) -> bool {
        Self::is_never_auto_trusted(kind)
            || (matches!(kind, ApprovalKind::BinaryWrite { .. })
                && target_path.is_some_and(Self::protected_binary_path))
            || (!matches!(kind, ApprovalKind::Command(_))
                && target_path
                    .is_some_and(|p| Self::is_single_approval_or_blocked_path_for_kind(kind, p)))
    }

    pub fn is_hard_redline_request(req: &ApprovalRequest) -> bool {
        if Self::is_never_auto_trusted(&req.kind) {
            return true;
        }
        if !matches!(req.kind, ApprovalKind::Command(_)) {
            let preview_is_delete = matches!(req.kind, ApprovalKind::Delete | ApprovalKind::Move);
            if req.verified_facts.files_preview.iter().any(|f| {
                let fp = Path::new(f);
                Self::is_axon_or_git_hook_path(fp)
                    || crate::security::write_policy::is_single_approval_or_blocked_path(
                        fp,
                        preview_is_delete,
                    )
            }) {
                return true;
            }
            if req
                .detail
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .any(|l| Self::detail_line_hits_redline(&req.kind, l))
            {
                return true;
            }
        }
        if matches!(req.kind, ApprovalKind::BinaryWrite { .. }) {
            if !req.detail.is_empty() && Self::protected_binary_path(Path::new(&req.detail)) {
                return true;
            }
            if req
                .verified_facts
                .files_preview
                .iter()
                .any(|f| Self::protected_binary_path(Path::new(f)))
            {
                return true;
            }
        }
        false
    }

    fn session_grant_key(workspace_id: &str, kind: &ApprovalKind) -> Option<SessionGrantKey> {
        match kind {
            ApprovalKind::FileWrite => Some(SessionGrantKey::FileWrite(workspace_id.to_string())),
            ApprovalKind::Move => Some(SessionGrantKey::Move(workspace_id.to_string())),
            ApprovalKind::Delete => Some(SessionGrantKey::Delete(workspace_id.to_string())),
            ApprovalKind::BinaryWrite { .. } => {
                Some(SessionGrantKey::BinaryWrite(workspace_id.to_string()))
            }
            ApprovalKind::Command(RiskLevel::Yellow) => {
                Some(SessionGrantKey::YellowCommand(workspace_id.to_string()))
            }
            _ => None,
        }
    }
}

fn strip_token_quotes(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|&c| c != '"' && c != '\'')
        .collect()
}

fn normalize_cmd_program_token(raw: &str) -> String {
    let unquoted = strip_token_quotes(raw);
    let leaf = unquoted
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&unquoted)
        .trim();
    let lower = leaf.to_ascii_lowercase();
    let mut s = lower.as_str();
    for ext in [".exe", ".cmd", ".bat", ".ps1", ".sh", ".com"] {
        if let Some(stripped) = s.strip_suffix(ext) {
            s = stripped;
            break;
        }
    }
    s.to_string()
}

struct TokenizedSegment {
    tokens: Vec<String>,
    token_has_unprotected_dollar: Vec<bool>,
    has_unclosed_quote: bool,
    first_token_quote_switches: usize,
}

fn split_command_tokens_quote_aware(seg: &str) -> TokenizedSegment {
    let mut tokens = Vec::new();
    let mut token_has_unprotected_dollar = Vec::new();
    let mut cur = String::new();
    let mut cur_has_unprotected_dollar = false;
    let mut quote: Option<char> = None;
    let mut quote_switches_in_cur = 0usize;
    let mut first_token_quote_switches = 0usize;

    for ch in seg.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                quote_switches_in_cur += 1;
            }
            Some(q) => {
                if q != '\'' && ch == '$' {
                    cur_has_unprotected_dollar = true;
                }
                cur.push(ch);
            }
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                quote_switches_in_cur += 1;
            }
            None if ch.is_whitespace() => {
                if !cur.trim().is_empty() {
                    if tokens.is_empty() {
                        first_token_quote_switches = quote_switches_in_cur;
                    }
                    tokens.push(std::mem::take(&mut cur));
                    token_has_unprotected_dollar.push(cur_has_unprotected_dollar);
                } else {
                    cur.clear();
                }
                cur_has_unprotected_dollar = false;
                quote_switches_in_cur = 0;
            }
            None => {
                if ch == '$' {
                    cur_has_unprotected_dollar = true;
                }
                cur.push(ch);
            }
        }
    }
    if !cur.trim().is_empty() {
        if tokens.is_empty() {
            first_token_quote_switches = quote_switches_in_cur;
        }
        tokens.push(cur);
        token_has_unprotected_dollar.push(cur_has_unprotected_dollar);
    }

    TokenizedSegment {
        tokens,
        token_has_unprotected_dollar,
        has_unclosed_quote: quote.is_some(),
        first_token_quote_switches,
    }
}

fn is_valid_windows_path_with_backslash(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let has_win_prefix = (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'\\')
        || raw.starts_with("\\\\")
        || raw.starts_with(".\\")
        || raw.starts_with("..\\");
    let lower = raw.to_ascii_lowercase();
    let has_bin_ext = [".exe", ".cmd", ".com"]
        .iter()
        .any(|ext| lower.ends_with(ext));
    has_win_prefix && has_bin_ext
}

fn is_allowed_pkg_manager_cmd_shim(raw: &str) -> bool {
    let trimmed = raw.trim();
    if !trimmed.to_ascii_lowercase().ends_with(".cmd") {
        return false;
    }
    if trimmed.contains(['/', '\\']) {
        let bytes = trimmed.as_bytes();
        let is_local_drive_abs = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/')
            && !trimmed.contains("..");
        if !is_local_drive_abs {
            return false;
        }
    }
    matches!(
        normalize_cmd_program_token(trimmed).as_str(),
        "npm" | "pnpm" | "yarn"
    )
}

fn has_direct_script_extension(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.ends_with(".cmd") {
        return !is_allowed_pkg_manager_cmd_shim(raw);
    }
    [
        ".ps1", ".psm1", ".psd1", ".sh", ".bash", ".zsh", ".bat", ".vbs", ".vbe", ".wsf", ".wsh",
        ".hta", ".py", ".pyw", ".pyz", ".pyzw", ".rb", ".pl", ".js", ".mjs", ".cjs", ".jse", ".ts",
        ".mts", ".cts",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

fn has_unquoted_shell_meta_ps(s: &str) -> bool {
    let mut quote: Option<char> = None;
    let mut prev_colon = false;
    for ch in s.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                prev_colon = false;
            }
            Some(q) => {
                if (q == '"' && matches!(ch, '$' | '`' | '\u{201C}'..='\u{201F}'))
                    || (q == '\'' && matches!(ch, '\u{2018}'..='\u{201B}'))
                {
                    return true;
                }
            }
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                prev_colon = false;
            }
            None => {
                if matches!(
                    ch,
                    '(' | ')'
                        | '{'
                        | '}'
                        | '['
                        | ']'
                        | '$'
                        | '`'
                        | '>'
                        | '<'
                        | '\u{2018}'..='\u{201F}'
                ) {
                    return true;
                }
                if ch == ':' {
                    if prev_colon {
                        return true;
                    }
                    prev_colon = true;
                } else {
                    prev_colon = false;
                }
            }
        }
    }
    quote.is_some()
}

fn has_unquoted_shell_meta_posix(s: &str) -> bool {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut prev_colon = false;
    for ch in s.chars() {
        if escaped {
            escaped = false;
            prev_colon = false;
            continue;
        }
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                    prev_colon = false;
                }
            }
            Some('"') => {
                if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    quote = None;
                    prev_colon = false;
                } else if matches!(ch, '$' | '`') {
                    return true;
                }
            }
            Some(_) => {}
            None if ch == '\\' => {
                escaped = true;
                prev_colon = false;
            }
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                prev_colon = false;
            }
            None => {
                if matches!(ch, '(' | ')' | '{' | '}' | '[' | ']' | '$' | '`' | '>' | '<') {
                    return true;
                }
                if ch == ':' {
                    if prev_colon {
                        return true;
                    }
                    prev_colon = true;
                } else {
                    prev_colon = false;
                }
            }
        }
    }
    quote.is_some()
}

fn has_unquoted_shell_meta(s: &str) -> bool {
    has_unquoted_shell_meta_ps(s) || has_unquoted_shell_meta_posix(s)
}

fn matches_versioned_program(w1: &str, base: &str) -> bool {
    let Some(rest) = w1.strip_prefix(base) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let first = rest.as_bytes()[0];
    first.is_ascii_digit() || first == b'.' || first == b'-'
}

fn is_forbidden_program_name(w1: &str) -> bool {
    if w1.is_empty() || w1.starts_with('!') {
        return true;
    }
    if [
        "python", "pythonw", "ruby", "perl", "php", "lua", "luajit", "node", "pwsh", "bash",
        "zsh", "ash", "dash", "ksh", "tclsh", "wish", "pypy",
    ]
    .iter()
    .any(|base| matches_versioned_program(w1, base))
    {
        return true;
    }
    matches!(
        w1,
        "."
            | "source"
            | "&"
            | "call"
            | "eval"
            | "exec"
            | "env"
            | "xargs"
            | "sudo"
            | "su"
            | "doas"
            | "nohup"
            | "timeout"
            | "nice"
            | "stdbuf"
            | "command"
            | "builtin"
            | "wsl"
            | "wslg"
            | "time"
            | "!"
            | "if"
            | "then"
            | "else"
            | "elif"
            | "fi"
            | "for"
            | "while"
            | "until"
            | "do"
            | "done"
            | "case"
            | "coproc"
            | "alias"
            | "ssh"
            | "strace"
            | "ltrace"
            | "watch"
            | "setsid"
            | "ionice"
            | "taskset"
            | "add-type"
            | "start-job"
            | "sajb"
            | "start-threadjob"
            | "foreach-object"
            | "foreach"
            | "%"
            | "?"
            | "where-object"
            | "sal"
            | "set-alias"
            | "new-alias"
            | "nal"
            | "ipmo"
            | "import-module"
            | "iwmi"
            | "invoke-wmimethod"
            | "icim"
            | "invoke-cimmethod"
            | "tee"
            | "tee-object"
            | "out-file"
            | "set-content"
            | "add-content"
            | "sc"
            | "ac"
            | "new-item"
            | "ni"
            | "powershell"
            | "cmd"
            | "sh"
            | "fish"
            | "csh"
            | "tcsh"
            | "py"
            | "pip"
            | "pip3"
            | "nodejs"
            | "deno"
            | "bun"
            | "bunx"
            | "tsx"
            | "ts-node"
            | "npx"
            | "pnpx"
            | "uvx"
            | "pipx"
            | "awk"
            | "gawk"
            | "sed"
            | "find"
            | "wscript"
            | "cscript"
            | "mshta"
            | "rundll32"
            | "regsvr32"
            | "certutil"
            | "bitsadmin"
            | "conhost"
            | "forfiles"
            | "wmic"
            | "pcalua"
            | "schtasks"
            | "osascript"
            | "busybox"
            | "expect"
            | "unshare"
            | "nsenter"
            | "script"
            | "rlwrap"
            | "gdb"
            | "lldb"
            | "rsync"
            | "curl"
            | "wget"
            | "iwr"
            | "irm"
            | "invoke-webrequest"
            | "invoke-restmethod"
            | "si"
            | "set-item"
            | "ipal"
            | "import-alias"
            | "invoke-expression"
            | "iex"
            | "start-process"
            | "saps"
            | "invoke-command"
            | "icm"
            | "invoke-item"
            | "ii"
            | "start"
    )
}

fn is_file_copy_move_rename_program(w1: &str) -> bool {
    matches!(
        w1,
        "cp" | "copy"
            | "cpi"
            | "copy-item"
            | "mv"
            | "move"
            | "mi"
            | "move-item"
            | "ren"
            | "rni"
            | "rename-item"
    )
}

fn is_high_risk_copy_move_arg(raw_arg: &str) -> bool {
    let stripped = strip_token_quotes(raw_arg).replace('^', "");
    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.starts_with('~')
        || trimmed.contains(':')
    {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    let norm_slash = lower.replace('\\', "/");
    if norm_slash.contains("..") {
        return true;
    }
    if norm_slash.contains(".git/hooks")
        || norm_slash.contains(".axonignore")
        || norm_slash.contains(".lingoignore")
        || norm_slash == ".axon"
        || norm_slash.starts_with(".axon/")
        || norm_slash.contains("/.axon/")
        || norm_slash == ".lingo"
        || norm_slash.starts_with(".lingo/")
        || norm_slash.contains("/.lingo/")
    {
        return true;
    }
    let ext_target = norm_slash.trim_end_matches(['.', ' ']);
    const HIGH_RISK_EXTS: &[&str] = &[
        ".ps1", ".bat", ".cmd", ".sh", ".bash", ".zsh", ".hta", ".py", ".pyw", ".pyz", ".pyzw",
        ".js", ".mjs", ".cjs", ".jse", ".ts", ".mts", ".cts", ".vbs", ".vbe", ".wsf", ".wsh",
        ".psm1", ".psd1", ".rb", ".pl", ".php", ".lua", ".exe", ".dll", ".com", ".msi", ".scr",
        ".pif",
    ];
    HIGH_RISK_EXTS
        .iter()
        .any(|ext| norm_slash.ends_with(ext) || ext_target.ends_with(ext))
}

fn arg_has_unprotected_dollar(
    idx: usize,
    raw_arg: &str,
    unprotected_dollars: Option<&[bool]>,
) -> bool {
    unprotected_dollars
        .and_then(|flags| flags.get(idx).copied())
        .unwrap_or_else(|| raw_arg.contains('$'))
}

fn is_forbidden_pkg_or_git_tokens(w1: &str, tokens: &[String]) -> bool {
    is_forbidden_pkg_or_git_tokens_with_meta(w1, tokens, None)
}

fn is_forbidden_pkg_or_git_tokens_with_meta(
    w1: &str,
    tokens: &[String],
    unprotected_dollars: Option<&[bool]>,
) -> bool {
    if matches!(w1, "npm" | "pnpm" | "yarn" | "bun") {
        if tokens.len() < 2 {
            return false;
        }
        for (idx, raw_arg) in tokens.iter().enumerate().skip(1) {
            if arg_has_unprotected_dollar(idx, raw_arg, unprotected_dollars) {
                return true;
            }
            let norm = strip_token_quotes(raw_arg)
                .replace(['\\', '^'], "")
                .to_ascii_lowercase();
            if matches!(
                norm.as_str(),
                "run" | "run-script" | "exec" | "x" | "dlx" | "explore" | "eval"
            ) || norm.starts_with("--script-shell")
                || norm.starts_with("--shell")
                || norm.starts_with("--userconfig")
                || norm.starts_with("--user-config")
                || norm.starts_with("--globalconfig")
                || norm.starts_with("--global-config")
                || norm.starts_with("--onload-script")
                || norm == "-c"
                || norm.starts_with("-c=")
                || norm == "--prefix"
                || norm.starts_with("--prefix=")
                || norm == "--cwd"
                || norm.starts_with("--cwd=")
                || norm == "--dir"
                || norm.starts_with("--dir=")
            {
                return true;
            }
        }
        let raw_sub = &tokens[1];
        if raw_sub.contains('\\') || raw_sub.contains('^') {
            return true;
        }
        let sub = strip_token_quotes(raw_sub).to_ascii_lowercase();
        if tokens.len() == 2 && matches!(sub.as_str(), "--version" | "-v") {
            return false;
        }
        if sub.starts_with('-') {
            return true;
        }
        if !matches!(
            sub.as_str(),
            "test" | "install" | "ci" | "audit" | "list" | "ls" | "outdated" | "why" | "info"
                | "view"
        ) {
            return true;
        }
        return false;
    }

    if w1 == "git" {
        if tokens.len() < 2 {
            return false;
        }
        let raw_sub = &tokens[1];
        if raw_sub.contains('\\') || raw_sub.contains('^') {
            return true;
        }
        let sub = strip_token_quotes(raw_sub).to_ascii_lowercase();
        if tokens.len() == 2 && matches!(sub.as_str(), "--version" | "-v") {
            return false;
        }
        if sub.starts_with('-') {
            return true;
        }
        if !matches!(
            sub.as_str(),
            "status"
                | "diff"
                | "log"
                | "branch"
                | "show"
                | "rev-parse"
                | "describe"
                | "shortlog"
                | "blame"
                | "grep"
                | "ls-files"
                | "ls-tree"
                | "cat-file"
                | "add"
                | "commit"
                | "switch"
                | "restore"
                | "stash"
                | "tag"
                | "remote"
        ) {
            return true;
        }
        let mut tag_has_msg = false;
        let mut tag_wants_editor = false;
        for (idx, raw_arg) in tokens.iter().enumerate().skip(1) {
            if arg_has_unprotected_dollar(idx, raw_arg, unprotected_dollars) {
                return true;
            }
            let raw_clean = strip_token_quotes(raw_arg).replace(['\\', '^'], "");
            let norm = raw_clean.to_ascii_lowercase();
            if sub == "grep"
                && ((raw_clean.starts_with('-')
                    && !raw_clean.starts_with("--")
                    && raw_clean.contains('O'))
                    || norm.starts_with("--op"))
            {
                return true;
            }
            if matches!(
                norm.as_str(),
                "-c"
                    | "--config-env"
                    | "--exec-path"
                    | "--git-dir"
                    | "--work-tree"
                    | "--no-pager"
                    | "--upload-pack"
                    | "--receive-pack"
                    | "--ext-diff"
                    | "exec"
                    | "daemon"
                    | "upload-pack"
                    | "receive-pack"
                    | "filter-branch"
                    | "hook"
            ) || norm.starts_with("-c=")
                || norm.starts_with("--config-env=")
                || norm.starts_with("--exec-path=")
                || norm.starts_with("--git-dir=")
                || norm.starts_with("--work-tree=")
                || norm.starts_with("--upload-pack=")
                || norm.starts_with("--receive-pack=")
                || norm.starts_with("--outpu")
                || norm.starts_with("--ed")
                || (matches!(sub.as_str(), "branch" | "tag") && norm.starts_with("--e"))
                || norm.starts_with("--ext-d")
            {
                return true;
            }
            if sub == "tag" && idx >= 2 {
                let is_short = raw_clean.starts_with('-') && !raw_clean.starts_with("--");
                if is_short && raw_clean[1..].contains('e') {
                    return true;
                }
                if norm.starts_with("--message=")
                    || norm.starts_with("--file=")
                    || ((norm == "--message" || norm == "--file")
                        && tokens.get(idx + 1).is_some())
                {
                    tag_has_msg = true;
                } else if is_short {
                    let flags = &raw_clean[1..];
                    if flags.contains('m') || flags.contains('F') {
                        let ends_with_val_flag =
                            flags.ends_with('m') || flags.ends_with('F');
                        if !ends_with_val_flag || tokens.get(idx + 1).is_some() {
                            tag_has_msg = true;
                        }
                    }
                    if flags.contains('a') || flags.contains('s') || flags.contains('u') {
                        tag_wants_editor = true;
                    }
                }
                if norm.starts_with("--a")
                    || norm.starts_with("--si")
                    || norm.starts_with("--lo")
                {
                    tag_wants_editor = true;
                }
            }
        }
        if sub == "tag" && tag_wants_editor && !tag_has_msg {
            return true;
        }
    }

    false
}

fn is_segment_high_risk(seg: &str) -> bool {
    if has_unquoted_shell_meta(seg) {
        return true;
    }
    let parsed = split_command_tokens_quote_aware(seg);
    if parsed.has_unclosed_quote {
        return true;
    }
    let Some(first_raw) = parsed.tokens.first() else {
        return false;
    };
    if first_raw.contains('"') || first_raw.contains('\'') {
        return true;
    }
    if first_raw.starts_with('.')
        && (first_raw.contains('(') || parsed.first_token_quote_switches > 0)
    {
        return true;
    }
    if first_raw.chars().any(char::is_whitespace) {
        if parsed.first_token_quote_switches > 2
            || (!first_raw.contains('/') && !first_raw.contains('\\'))
        {
            return true;
        }
        let leaf = first_raw.rsplit(['/', '\\']).next().unwrap_or(first_raw);
        if leaf.chars().any(char::is_whitespace) {
            return true;
        }
    }
    if first_raw.contains('=')
        || first_raw.contains('^')
        || first_raw.contains('$')
        || first_raw.contains("::")
        || first_raw.starts_with('&')
        || first_raw.starts_with('(')
        || first_raw.starts_with('{')
        || first_raw.starts_with('[')
        || first_raw.starts_with('!')
    {
        return true;
    }
    if has_direct_script_extension(first_raw) {
        return true;
    }
    if first_raw.contains('\\') {
        let unescaped_all = first_raw.replace('\\', "");
        let unescaped_leaf = first_raw
            .rsplit('/')
            .next()
            .unwrap_or(first_raw)
            .replace('\\', "");
        if is_forbidden_program_name(&normalize_cmd_program_token(&unescaped_all))
            || is_forbidden_program_name(&normalize_cmd_program_token(&unescaped_leaf))
            || !is_valid_windows_path_with_backslash(first_raw)
        {
            return true;
        }
    }
    let w1 = normalize_cmd_program_token(first_raw);
    if is_forbidden_program_name(&w1) {
        return true;
    }
    if is_file_copy_move_rename_program(&w1)
        && parsed
            .tokens
            .iter()
            .skip(1)
            .any(|arg| is_high_risk_copy_move_arg(arg))
    {
        return true;
    }
    is_forbidden_pkg_or_git_tokens_with_meta(
        &w1,
        &parsed.tokens,
        Some(&parsed.token_has_unprotected_dollar),
    )
}

pub fn extract_safe_command_prefix(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return None;
    }
    const FORBIDDEN_OPS: &[&str] = &[
        "&&", "||", "|", ">", "<", ";", "$", "`", "\n", "\r", "%", "^", "(", ")", "{", "}", "[",
        "]", "::", "&", "\"", "'", "\u{2018}", "\u{2019}", "\u{201A}", "\u{201B}", "\u{201C}",
        "\u{201D}", "\u{201E}", "\u{201F}",
    ];
    if FORBIDDEN_OPS.iter().any(|op| trimmed.contains(op)) {
        return None;
    }

    let tokens: Vec<String> = trimmed.split_whitespace().map(str::to_string).collect();
    if tokens.len() < 2 {
        return None;
    }
    let raw_w1 = &tokens[0];
    let raw_w2 = &tokens[1];
    if raw_w1.contains('/')
        || raw_w1.contains('\\')
        || raw_w1.contains(':')
        || raw_w1.contains('=')
        || raw_w1.starts_with('-')
        || raw_w1.starts_with('.')
        || raw_w2.contains('/')
        || raw_w2.contains('\\')
        || raw_w2.contains(':')
        || raw_w2.contains('=')
        || raw_w2.starts_with('-')
        || raw_w2.starts_with('.')
    {
        return None;
    }

    if has_direct_script_extension(raw_w1) {
        return None;
    }
    let w1 = normalize_cmd_program_token(raw_w1);
    let w2 = raw_w2.to_ascii_lowercase();
    if w1.is_empty() || w2.is_empty() {
        return None;
    }
    if is_forbidden_program_name(&w1)
        || is_file_copy_move_rename_program(&w1)
        || is_forbidden_pkg_or_git_tokens(&w1, &tokens)
    {
        return None;
    }
    Some(format!("{} {}", w1, w2))
}

pub fn extract_safe_command_prefix_from_facts(facts: &VerifiedApprovalFacts) -> Option<String> {
    facts
        .raw_command
        .as_deref()
        .and_then(extract_safe_command_prefix)
}

fn is_interpreter_or_high_risk_launcher(req: &ApprovalRequest) -> bool {
    if !matches!(req.kind, ApprovalKind::Command(_)) {
        return false;
    }
    let cmd = req
        .verified_facts
        .raw_command
        .as_deref()
        .or(req.editable_command.as_deref())
        .unwrap_or(&req.detail);
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.contains("$(")
        || trimmed.contains('`')
        || trimmed.contains("<(")
        || trimmed.contains(">(")
        || has_unquoted_shell_meta(trimmed)
    {
        return true;
    }
    if split_command_tokens_quote_aware(trimmed).has_unclosed_quote {
        return true;
    }
    for outer_seg in trimmed.split([';', '|', '\n', '\r']) {
        let outer_trimmed = outer_seg.trim();
        if outer_trimmed.is_empty() {
            continue;
        }
        if outer_trimmed.starts_with('&') {
            return true;
        }
        for and_seg in outer_trimmed.split("&&") {
            let and_trimmed = and_seg.trim();
            if and_trimmed.is_empty() {
                continue;
            }
            if and_trimmed.starts_with('&') {
                return true;
            }
            for seg in and_trimmed.split('&') {
                let s = seg.trim();
                if s.is_empty() {
                    continue;
                }
                if is_segment_high_risk(s) {
                    return true;
                }
            }
        }
    }
    false
}

fn normalize_key_path(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    {
        s.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_req(id: &str) -> ApprovalRequest {
        ApprovalRequest {
            id: id.to_string(),
            workspace_id: "ws-1".to_string(),
            kind: ApprovalKind::Delete,
            title: format!("Delete {}", id),
            detail: "detail".to_string(),
            diff_preview: None,
            allow_session_grant: false,
            editable_command: None,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn fifo_queue_and_deny_all_unblock_immediately() {
        let gate = ApprovalGate::new(60);
        let g1 = gate.clone();
        let g2 = gate.clone();
        let t1 = tokio::spawn(async move { g1.request(mk_req("req-1"), &|_| {}).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        let t2 = tokio::spawn(async move { g2.request(mk_req("req-2"), &|_| {}).await });
        tokio::time::sleep(Duration::from_millis(20)).await;

        assert_eq!(gate.pending_count(), 2);
        assert_eq!(gate.next_pending_request().map(|r| r.id), Some("req-1".into()));

        assert!(gate.resolve("req-1", true, false));
        assert_eq!(t1.await.unwrap(), ApprovalDecision::ApprovedOnce);
        assert_eq!(gate.pending_count(), 1);
        assert_eq!(gate.next_pending_request().map(|r| r.id), Some("req-2".into()));

        assert_eq!(gate.deny_all_pending(), 1);
        assert_eq!(t2.await.unwrap(), ApprovalDecision::Denied);
        assert_eq!(gate.pending_count(), 0);
        assert_eq!(gate.next_pending_request(), None);
    }

    #[tokio::test]
    async fn workspace_trust_auto_approves_routine_ops_and_queued_batch_but_keeps_red_strict() {
        let gate = ApprovalGate::new(60);
        let g1 = gate.clone();
        let g2 = gate.clone();
        let g3 = gate.clone();

        let t_write = tokio::spawn(async move {
            g1.request(
                ApprovalRequest {
                    id: "q-write".into(),
                    workspace_id: "ws-trust".into(),
                    kind: ApprovalKind::FileWrite,
                    title: "write".into(),
                    detail: "a.txt".into(),
                    diff_preview: None,
                    allow_session_grant: true,
                    editable_command: None,
                    ..Default::default()
                },
                &|_| {},
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(15)).await;
        let t_move = tokio::spawn(async move {
            g2.request(
                ApprovalRequest {
                    id: "q-move".into(),
                    workspace_id: "ws-trust".into(),
                    kind: ApprovalKind::Move,
                    title: "move".into(),
                    detail: "a -> b".into(),
                    diff_preview: None,
                    allow_session_grant: true,
                    editable_command: None,
                    ..Default::default()
                },
                &|_| {},
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(15)).await;
        let t_red = tokio::spawn(async move {
            g3.request(
                ApprovalRequest {
                    id: "q-red".into(),
                    workspace_id: "ws-trust".into(),
                    kind: ApprovalKind::Command(RiskLevel::Red),
                    title: "red".into(),
                    detail: "rm -rf /".into(),
                    diff_preview: None,
                    allow_session_grant: false,
                    editable_command: Some("rm -rf /".into()),
                    ..Default::default()
                },
                &|_| {},
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(15)).await;

        assert_eq!(gate.pending_count(), 3);
        // Trusting the workspace via the first request cascades to q-move, leaving only q-red!
        assert!(gate.resolve_with_options("q-write", true, true, true, None));
        assert!(matches!(t_write.await.unwrap(), ApprovalDecision::ApprovedSession { .. }));
        assert!(matches!(t_move.await.unwrap(), ApprovalDecision::ApprovedSession { .. }));
        assert!(gate.is_workspace_trusted("ws-trust"));
        assert_eq!(gate.pending_count(), 1);
        assert_eq!(gate.next_pending_request().map(|r| r.id), Some("q-red".into()));

        // Subsequent Delete & Yellow commands auto-approve immediately without calling sink
        let sink_called = Arc::new(AtomicBool::new(false));
        let sc = Arc::clone(&sink_called);
        let del_dec = gate
            .request(
                ApprovalRequest {
                    id: "auto-del".into(),
                    workspace_id: "ws-trust".into(),
                    kind: ApprovalKind::Delete,
                    title: "del".into(),
                    detail: "tmp.txt".into(),
                    diff_preview: None,
                    allow_session_grant: true,
                    editable_command: None,
                    ..Default::default()
                },
                &move |_| {
                    sc.store(true, Ordering::SeqCst);
                },
            )
            .await;
        assert!(matches!(del_dec, ApprovalDecision::ApprovedSession { .. }));
        assert!(!sink_called.load(Ordering::SeqCst));

        // ScriptWrite still prompts even in a trusted workspace
        let sc2 = Arc::clone(&sink_called);
        let g4 = gate.clone();
        let script_dec = gate
            .request(
                ApprovalRequest {
                    id: "script-1".into(),
                    workspace_id: "ws-trust".into(),
                    kind: ApprovalKind::ScriptWrite,
                    title: "script".into(),
                    detail: "deploy.ps1".into(),
                    diff_preview: None,
                    allow_session_grant: false,
                    editable_command: None,
                    ..Default::default()
                },
                &move |r| {
                    sc2.store(true, Ordering::SeqCst);
                    assert!(g4.resolve_with_options(&r.id, true, true, true, None));
                },
            )
            .await;
        assert!(sink_called.load(Ordering::SeqCst));
        assert_eq!(script_dec, ApprovalDecision::ApprovedOnce);

        // Clean up q-red and verify revoke + clear drop workspace trust
        assert!(gate.resolve("q-red", false, false));
        assert_eq!(t_red.await.unwrap(), ApprovalDecision::Denied);
        gate.revoke_workspace_trust("ws-trust");
        assert!(!gate.is_workspace_trusted("ws-trust"));
    }

    #[tokio::test]
    async fn session_grant_covers_move_delete_and_binary_write() {
        let gate = ApprovalGate::new(60);
        let g_cb = gate.clone();
        let first = gate
            .request(
                ApprovalRequest {
                    id: "mv-1".into(),
                    workspace_id: "ws-2".into(),
                    kind: ApprovalKind::Move,
                    title: "mv".into(),
                    detail: "a -> b".into(),
                    diff_preview: None,
                    allow_session_grant: true,
                    editable_command: None,
                    ..Default::default()
                },
                &move |r| {
                    assert!(g_cb.resolve(&r.id, true, true));
                },
            )
            .await;
        assert!(matches!(first, ApprovalDecision::ApprovedSession { .. }));

        let second = gate
            .request(
                ApprovalRequest {
                    id: "mv-2".into(),
                    workspace_id: "ws-2".into(),
                    kind: ApprovalKind::Move,
                    title: "mv".into(),
                    detail: "c -> d".into(),
                    diff_preview: None,
                    allow_session_grant: true,
                    editable_command: None,
                    ..Default::default()
                },
                &|_| panic!("second move should be auto-approved by session grant"),
            )
            .await;
        assert!(matches!(second, ApprovalDecision::ApprovedSession { .. }));

        let g_bin = gate.clone();
        let bin1 = gate
            .request_with_target(
                ApprovalRequest {
                    id: "bin-1".into(),
                    workspace_id: "ws-2".into(),
                    kind: ApprovalKind::BinaryWrite { chunk_token: None },
                    title: "bin".into(),
                    detail: "a.bin".into(),
                    diff_preview: None,
                    allow_session_grant: true,
                    editable_command: None,
                    ..Default::default()
                },
                Some(PathBuf::from("a.bin")),
                &move |r| {
                    assert!(g_bin.resolve(&r.id, true, true));
                },
            )
            .await;
        assert!(matches!(bin1, ApprovalDecision::ApprovedSession { chunk_token: Some(_) }));

        let bin2 = gate
            .request_with_target(
                ApprovalRequest {
                    id: "bin-2".into(),
                    workspace_id: "ws-2".into(),
                    kind: ApprovalKind::BinaryWrite { chunk_token: None },
                    title: "bin".into(),
                    detail: "b.bin".into(),
                    diff_preview: None,
                    allow_session_grant: true,
                    editable_command: None,
                    ..Default::default()
                },
                Some(PathBuf::from("b.bin")),
                &|_| panic!("second binary write should be auto-approved by session grant"),
            )
            .await;
        assert!(matches!(bin2, ApprovalDecision::ApprovedSession { chunk_token: Some(_) }));
    }

    #[tokio::test]
    async fn parked_retry_keeps_pending_emits_reminder_and_grants_single_use_pass() {
        use std::sync::atomic::AtomicUsize;

        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(40),
            Duration::from_millis(80),
            Duration::from_secs(60),
        );
        let reminder_calls = Arc::new(AtomicUsize::new(0));
        let rem_cb = Arc::clone(&reminder_calls);
        gate.set_reminder_sink(Arc::new(move |_| {
            rem_cb.fetch_add(1, Ordering::SeqCst);
        }));

        let fp = ApprovalFingerprint {
            workspace_id: "ws-park".into(),
            tool_name: "run_command".into(),
            canonical_args_hash: "hash_a".into(),
        };
        let sink_calls = Arc::new(AtomicUsize::new(0));
        let sc = Arc::clone(&sink_calls);
        let req1 = ApprovalRequest {
            id: "park-1".into(),
            workspace_id: "ws-park".into(),
            kind: ApprovalKind::Command(RiskLevel::Yellow),
            title: "cmd".into(),
            detail: "npm test".into(),
            fingerprint: Some(fp.clone()),
            ..Default::default()
        };

        // 1. After park_after (40ms), returns ParkedRetry while keeping entry pending
        let dec1 = gate
            .request(req1, &move |_| {
                sc.fetch_add(1, Ordering::SeqCst);
            })
            .await;
        assert_eq!(dec1, ApprovalDecision::ParkedRetry);
        assert_eq!(gate.pending_count(), 1);
        assert_eq!(sink_calls.load(Ordering::SeqCst), 1);

        // 2. Retry before user decides attaches to existing entry without duplicate popup
        let sc2 = Arc::clone(&sink_calls);
        let req2 = ApprovalRequest {
            id: "park-1-retry".into(),
            workspace_id: "ws-park".into(),
            kind: ApprovalKind::Command(RiskLevel::Yellow),
            title: "cmd".into(),
            detail: "npm test".into(),
            fingerprint: Some(fp.clone()),
            ..Default::default()
        };
        let dec2 = gate
            .request(req2, &move |_| {
                sc2.fetch_add(1, Ordering::SeqCst);
            })
            .await;
        assert_eq!(dec2, ApprovalDecision::ParkedRetry);
        assert_eq!(sink_calls.load(Ordering::SeqCst), 1);
        assert_eq!(gate.pending_count(), 1);

        // 3. Reminder fires once after remind_after (80ms)
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(reminder_calls.load(Ordering::SeqCst), 1);

        // 4. User approves parked entry -> creates single-use pass for same fingerprint
        assert!(gate.resolve("park-1", true, false));
        assert_eq!(gate.pending_count(), 0);

        // Same fingerprint consumes single-use pass without prompting
        let sc3 = Arc::clone(&sink_calls);
        let req3 = ApprovalRequest {
            id: "park-1-pass".into(),
            workspace_id: "ws-park".into(),
            kind: ApprovalKind::Command(RiskLevel::Yellow),
            title: "cmd".into(),
            detail: "npm test".into(),
            fingerprint: Some(fp.clone()),
            ..Default::default()
        };
        let dec3 = gate
            .request(req3, &move |_| {
                sc3.fetch_add(1, Ordering::SeqCst);
            })
            .await;
        assert_eq!(dec3, ApprovalDecision::ApprovedOnce);
        assert_eq!(sink_calls.load(Ordering::SeqCst), 1);

        // Second retry with same fingerprint must prompt again (strictly single-use!)
        let g4 = gate.clone();
        let sc4 = Arc::clone(&sink_calls);
        let req4 = ApprovalRequest {
            id: "park-1-second".into(),
            workspace_id: "ws-park".into(),
            kind: ApprovalKind::Command(RiskLevel::Yellow),
            title: "cmd".into(),
            detail: "npm test".into(),
            fingerprint: Some(fp),
            ..Default::default()
        };
        let dec4 = gate
            .request(req4, &move |r| {
                sc4.fetch_add(1, Ordering::SeqCst);
                assert!(g4.resolve(&r.id, false, false));
            })
            .await;
        assert_eq!(dec4, ApprovalDecision::Denied);
        assert_eq!(sink_calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn deny_all_and_kill_switch_clear_pending_and_one_time_passes() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let fp = ApprovalFingerprint {
            workspace_id: "ws-clear".into(),
            tool_name: "delete_path".into(),
            canonical_args_hash: "h1".into(),
        };
        let dec = gate
            .request(
                ApprovalRequest {
                    id: "clr-1".into(),
                    workspace_id: "ws-clear".into(),
                    kind: ApprovalKind::Delete,
                    fingerprint: Some(fp.clone()),
                    ..Default::default()
                },
                &|_| {},
            )
            .await;
        assert_eq!(dec, ApprovalDecision::ParkedRetry);
        assert!(gate.resolve("clr-1", true, false));

        // Clear via deny_all_and_clear_passes before consuming pass
        gate.deny_all_and_clear_passes();
        let g_chk = gate.clone();
        let prompted = Arc::new(AtomicBool::new(false));
        let p_flag = Arc::clone(&prompted);
        let dec2 = gate
            .request(
                ApprovalRequest {
                    id: "clr-2".into(),
                    workspace_id: "ws-clear".into(),
                    kind: ApprovalKind::Delete,
                    fingerprint: Some(fp.clone()),
                    ..Default::default()
                },
                &move |r| {
                    p_flag.store(true, Ordering::SeqCst);
                    g_chk.resolve(&r.id, false, false);
                },
            )
            .await;
        assert!(prompted.load(Ordering::SeqCst));
        assert_eq!(dec2, ApprovalDecision::Denied);

        // Also test kill switch clears passes
        let _ = gate
            .request(
                ApprovalRequest {
                    id: "ks-p1".into(),
                    workspace_id: "ws-clear".into(),
                    kind: ApprovalKind::Delete,
                    fingerprint: Some(fp.clone()),
                    ..Default::default()
                },
                &|_| {},
            )
            .await;
        assert!(gate.resolve("ks-p1", true, false));
        gate.trigger_kill_switch();
        gate.release_kill_switch();
        let g_chk2 = gate.clone();
        let prompted2 = Arc::new(AtomicBool::new(false));
        let p_flag2 = Arc::clone(&prompted2);
        let dec3 = gate
            .request(
                ApprovalRequest {
                    id: "ks-p2".into(),
                    workspace_id: "ws-clear".into(),
                    kind: ApprovalKind::Delete,
                    fingerprint: Some(fp),
                    ..Default::default()
                },
                &move |r| {
                    p_flag2.store(true, Ordering::SeqCst);
                    g_chk2.resolve(&r.id, false, false);
                },
            )
            .await;
        assert!(prompted2.load(Ordering::SeqCst));
        assert_eq!(dec3, ApprovalDecision::Denied);
    }

    #[tokio::test]
    async fn concurrent_same_fingerprint_waiters_both_receive_approved_once() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(500),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let fp = ApprovalFingerprint {
            workspace_id: "ws-conc".into(),
            tool_name: "write_file".into(),
            canonical_args_hash: "same-hash".into(),
        };
        let sink_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let sc1 = Arc::clone(&sink_count);
        let sc2 = Arc::clone(&sink_count);

        let g1 = gate.clone();
        let fp1 = fp.clone();
        let h1 = tokio::spawn(async move {
            g1.request(
                ApprovalRequest {
                    id: "req-1".into(),
                    workspace_id: "ws-conc".into(),
                    kind: ApprovalKind::FileWrite,
                    fingerprint: Some(fp1),
                    ..Default::default()
                },
                &move |_| {
                    sc1.fetch_add(1, Ordering::SeqCst);
                },
            )
            .await
        });

        // Ensure req-1 is already registered in pending before req-2 joins
        while gate.pending_count() == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }

        let g2 = gate.clone();
        let fp2 = fp.clone();
        let h2 = tokio::spawn(async move {
            g2.request(
                ApprovalRequest {
                    id: "req-2".into(),
                    workspace_id: "ws-conc".into(),
                    kind: ApprovalKind::FileWrite,
                    fingerprint: Some(fp2),
                    ..Default::default()
                },
                &move |_| {
                    sc2.fetch_add(1, Ordering::SeqCst);
                },
            )
            .await
        });

        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(sink_count.load(Ordering::SeqCst), 1, "coalesced same-fingerprint request should emit once");
        assert!(gate.resolve("req-1", true, false));

        let (d1, d2) = tokio::join!(h1, h2);
        assert_eq!(d1.unwrap(), ApprovalDecision::ApprovedOnce);
        assert_eq!(d2.unwrap(), ApprovalDecision::ApprovedOnce);
    }

    #[tokio::test]
    async fn single_reject_preserves_unrelated_one_time_pass_and_other_pending_requests() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let fp_a = ApprovalFingerprint {
            workspace_id: "ws-a".into(),
            tool_name: "delete_path".into(),
            canonical_args_hash: "hash-a".into(),
        };
        let dec_a = gate
            .request(
                ApprovalRequest {
                    id: "req-A".into(),
                    workspace_id: "ws-a".into(),
                    kind: ApprovalKind::Delete,
                    fingerprint: Some(fp_a.clone()),
                    ..Default::default()
                },
                &|_| {},
            )
            .await;
        assert_eq!(dec_a, ApprovalDecision::ParkedRetry);
        assert!(gate.resolve("req-A", true, false));

        // Park two unrelated pending requests (req-B and req-C)
        let dec_b = gate
            .request(
                ApprovalRequest {
                    id: "req-B".into(),
                    workspace_id: "ws-b".into(),
                    kind: ApprovalKind::Delete,
                    ..Default::default()
                },
                &|_| {},
            )
            .await;
        assert_eq!(dec_b, ApprovalDecision::ParkedRetry);

        let dec_c = gate
            .request(
                ApprovalRequest {
                    id: "req-C".into(),
                    workspace_id: "ws-c".into(),
                    kind: ApprovalKind::Delete,
                    ..Default::default()
                },
                &|_| {},
            )
            .await;
        assert_eq!(dec_c, ApprovalDecision::ParkedRetry);

        // Single rejection of req-B must NOT clear req-C or req-A's one-time pass
        assert!(gate.resolve_with_options("req-B", false, false, false, None));
        assert_eq!(gate.next_pending_request().map(|r| r.id), Some("req-C".to_string()));

        let retry_a = gate
            .request(
                ApprovalRequest {
                    id: "req-A-retry".into(),
                    workspace_id: "ws-a".into(),
                    kind: ApprovalKind::Delete,
                    fingerprint: Some(fp_a),
                    ..Default::default()
                },
                &|_| panic!("req-A one-time pass must remain valid after unrelated req-B rejection"),
            )
            .await;
        assert_eq!(retry_a, ApprovalDecision::ApprovedOnce);
    }

    #[tokio::test]
    async fn protected_binary_and_phone_sensitive_never_auto_approved_by_workspace_trust_or_session_grant() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        gate.trust_workspace("ws-trusted");

        // Grant Yellow command and normal BinaryWrite session grants as well
        let g1 = gate.clone();
        let t_cmd = tokio::spawn(async move {
            g1.request(
                ApprovalRequest {
                    id: "seed-yellow".into(),
                    workspace_id: "ws-other".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    allow_session_grant: true,
                    ..Default::default()
                },
                &|_| {},
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(gate.resolve("seed-yellow", true, true));
        assert!(matches!(t_cmd.await.unwrap(), ApprovalDecision::ApprovedSession { .. }));

        // 1. Protected binary targets (.git/hooks, .axon/.lingo, script) must NOT be auto-approved even when trusted
        for (idx, rel) in [".git/hooks/pre-commit", ".axon/rules.json", ".lingo/rules.json", "deploy.ps1"].iter().enumerate() {
            let dec = gate
                .request_with_target(
                    ApprovalRequest {
                        id: format!("bin-prot-{}", idx),
                        workspace_id: "ws-trusted".into(),
                        kind: ApprovalKind::BinaryWrite { chunk_token: None },
                        allow_session_grant: true,
                        ..Default::default()
                    },
                    Some(PathBuf::from(rel)),
                    &|_| {},
                )
                .await;
            assert_eq!(
                dec,
                ApprovalDecision::ParkedRetry,
                "protected binary path {} must require explicit approval",
                rel
            );
        }

        // 2. PhoneSensitive(input/open_app) must NOT inherit workspace trust or Yellow command grant
        for action in ["input", "open_app"] {
            let dec = gate
                .request(
                    ApprovalRequest {
                        id: format!("phone-{}", action),
                        workspace_id: "ws-trusted".into(),
                        kind: ApprovalKind::PhoneSensitive(action.to_string()),
                        allow_session_grant: true,
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await;
            assert_eq!(
                dec,
                ApprovalDecision::ParkedRetry,
                "PhoneSensitive({}) must require explicit approval even in trusted workspace",
                action
            );
        }
        gate.deny_all_and_clear_passes();
    }

    #[test]
    fn default_park_after_is_45_seconds() {
        assert_eq!(DEFAULT_PARK_AFTER, Duration::from_secs(45));
    }

    #[test]
    fn extract_safe_command_prefix_enforces_two_word_safe_rules() {
        assert_eq!(
            extract_safe_command_prefix("npm test"),
            Some("npm test".to_string())
        );
        assert_eq!(
            extract_safe_command_prefix("cargo test -j 2"),
            Some("cargo test".to_string())
        );
        assert_eq!(
            extract_safe_command_prefix("NPM.CMD test"),
            Some("npm test".to_string())
        );
        assert_eq!(
            extract_safe_command_prefix("git status"),
            Some("git status".to_string())
        );

        for rejected in [
            "",
            "npm",
            "npm run build",
            "npm exec vitest",
            "npx vitest",
            "git -c core.sshCommand=x status",
            "./npm test",
            "C:\\tools\\npm.cmd test",
            "powershell -c whoami",
            "pwsh -Command ls",
            "cmd /c dir",
            "bash -c id",
            "sh script.sh",
            "python a.py",
            "python3 -m pytest",
            "node index.js",
            "npm test && rm -rf /",
            "npm test\nwhoami",
            "npm test | cat",
            "npm test; whoami",
            "npm test $(id)",
            "\"bash\" script.sh",
            "'powershell' evil.ps1",
            "\"python\" evil.py",
            "\"npx\" foo",
            "\"npm\" \"run\" build",
            "npm \"run\" build",
            "npm \"exec\" vitest",
            "\"git\" \"-c\" core.sshCommand=evil status",
            "\"C:\\Program Files\\nodejs\\node.exe\" evil.js",
            "'\"C:\\Program Files\\nodejs\\node.exe\"' evil.js",
        ] {
            assert_eq!(
                extract_safe_command_prefix(rejected),
                None,
                "must reject prefix extraction for: {:?}",
                rejected
            );
        }
    }

    #[tokio::test]
    async fn trusted_workspace_still_prompts_for_interpreters_and_high_risk_launchers() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        gate.trust_workspace("ws-trust-interp");

        for cmd in [
            "python a.py",
            "powershell -c Get-Date",
            "node -e console.log(1)",
            "npm run build",
            "npx vitest",
            "git -c core.sshCommand=x status",
        ] {
            let dec = gate
                .request(
                    ApprovalRequest {
                        id: format!("interp-{}", cmd),
                        workspace_id: "ws-trust-interp".into(),
                        kind: ApprovalKind::Command(RiskLevel::Yellow),
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some(cmd.to_string()),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await;
            assert_eq!(
                dec,
                ApprovalDecision::ParkedRetry,
                "trusted workspace must NOT auto-approve {}",
                cmd
            );
        }
        gate.deny_all_and_clear_passes();
    }

    #[tokio::test]
    async fn quoted_interpreters_and_launchers_are_detected_and_not_auto_approved_in_trusted_workspace() {
        assert_eq!(
            normalize_cmd_program_token("\"C:\\Program Files\\nodejs\\node.exe\""),
            "node"
        );
        assert_eq!(normalize_cmd_program_token("'powershell.exe'"), "powershell");
        assert_eq!(normalize_cmd_program_token("p\"y\"thon.exe"), "python");

        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        gate.trust_workspace("ws_trusted");

        for cmd in [
            "\"bash\" script.sh",
            "'powershell' evil.ps1",
            "\"python\" evil.py",
            "\"npx\" foo",
            "\"npm\" \"run\" build",
            "npm \"run\" build",
            "npm \"exec\" vitest",
            "\"git\" \"-c\" core.sshCommand=evil status",
            "\"C:\\Program Files\\nodejs\\node.exe\" evil.js",
            "'\"C:\\Program Files\\nodejs\\node.exe\"' evil.js",
            "p\"y\"thon evil.py",
            "npm r\"u\"n build",
        ] {
            assert_eq!(
                extract_safe_command_prefix(cmd),
                None,
                "quoted command must not yield safe prefix: {:?}",
                cmd
            );
            let req = ApprovalRequest {
                id: format!("quoted-{}", cmd),
                workspace_id: "ws_trusted".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some(cmd.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(
                is_interpreter_or_high_risk_launcher(&req),
                "must detect quoted interpreter/launcher: {:?}",
                cmd
            );
            let prompted = Arc::new(AtomicBool::new(false));
            let prompted_flag = Arc::clone(&prompted);
            let dec = gate
                .request(req, &move |_| {
                    prompted_flag.store(true, Ordering::SeqCst);
                })
                .await;
            assert!(
                prompted.load(Ordering::SeqCst),
                "ws_trusted must prompt for quoted interpreter/launcher: {:?}",
                cmd
            );
            assert_eq!(
                dec,
                ApprovalDecision::ParkedRetry,
                "ws_trusted must NEVER auto-approve quoted interpreter/launcher: {:?}",
                cmd
            );
        }
        gate.deny_all_and_clear_passes();
    }

    #[tokio::test]
    async fn prefix_whitelist_only_reads_verified_raw_command_and_never_accepts_edited() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_secs(5),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let g1 = gate.clone();
        // Attempt to spoof editable_command while raw_command is python
        let d1 = gate
            .request(
                ApprovalRequest {
                    id: "spoof-1".into(),
                    workspace_id: "ws-pfx".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    allow_session_grant: true,
                    editable_command: Some("npm test".into()),
                    verified_facts: VerifiedApprovalFacts {
                        raw_command: Some("python evil.py".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &move |r| {
                    assert_eq!(r.allow_similar_prefix, None);
                    assert!(g1.resolve_with_prefix(
                        &r.id,
                        true,
                        false,
                        false,
                        Some("npm test".into()),
                        None
                    ));
                },
            )
            .await;
        assert_eq!(d1, ApprovalDecision::ApprovedOnce);
        assert!(gate.list_allowed_command_prefixes("ws-pfx").is_empty());

        // User-edited command (ApprovedEdited) must NEVER enter allowed_command_prefixes
        let g2 = gate.clone();
        let d2 = gate
            .request(
                ApprovalRequest {
                    id: "edit-2".into(),
                    workspace_id: "ws-pfx".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    allow_session_grant: true,
                    editable_command: Some("npm test".into()),
                    verified_facts: VerifiedApprovalFacts {
                        raw_command: Some("npm test".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &move |r| {
                    assert!(g2.resolve_with_prefix(
                        &r.id,
                        true,
                        true,
                        true,
                        Some("npm test".into()),
                        Some("cargo test".into())
                    ));
                },
            )
            .await;
        assert_eq!(
            d2,
            ApprovalDecision::ApprovedEdited {
                edited_command: "cargo test".into()
            }
        );
        assert!(gate.list_allowed_command_prefixes("ws-pfx").is_empty());
        assert!(!gate.is_workspace_trusted("ws-pfx"));

        // Legitimate allow_similar_prefix on verified raw_command ("npm test") auto-approves subsequent "npm test --watch=false"
        let g3 = gate.clone();
        let d3 = gate
            .request(
                ApprovalRequest {
                    id: "ok-3".into(),
                    workspace_id: "ws-pfx".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    allow_session_grant: true,
                    verified_facts: VerifiedApprovalFacts {
                        raw_command: Some("npm test".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &move |r| {
                    assert_eq!(r.allow_similar_prefix.as_deref(), Some("npm test"));
                    assert!(g3.resolve_with_prefix(
                        &r.id,
                        true,
                        false,
                        false,
                        Some("npm test".into()),
                        None
                    ));
                },
            )
            .await;
        assert!(matches!(d3, ApprovalDecision::ApprovedSession { .. }));
        assert_eq!(
            gate.list_allowed_command_prefixes("ws-pfx"),
            vec!["npm test"]
        );

        let d4 = gate
            .request(
                ApprovalRequest {
                    id: "ok-4".into(),
                    workspace_id: "ws-pfx".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    verified_facts: VerifiedApprovalFacts {
                        raw_command: Some("npm test --watch=false".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &|_| panic!("must auto-approve matching safe two-word prefix"),
            )
            .await;
        assert!(matches!(d4, ApprovalDecision::ApprovedSession { .. }));

        // Revoking prefix restores prompt
        assert!(gate.revoke_command_prefix("ws-pfx", "npm test"));
        assert!(gate.list_allowed_command_prefixes("ws-pfx").is_empty());
    }

    #[tokio::test]
    async fn oauth_pairing_and_window_screenshot_are_hard_redlines_skipping_one_time_passes_and_trust() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        gate.trust_workspace("ws-hr");

        let fp = ApprovalFingerprint {
            workspace_id: "ws-hr".into(),
            tool_name: "oauth".into(),
            canonical_args_hash: "h".into(),
        };

        // OAuthPairing must NEVER park (returns Denied on timeout and pending_count == 0)
        let d_oauth = gate
            .request(
                ApprovalRequest {
                    id: "oauth-1".into(),
                    workspace_id: "ws-hr".into(),
                    kind: ApprovalKind::OAuthPairing,
                    fingerprint: Some(fp.clone()),
                    allow_session_grant: true,
                    ..Default::default()
                },
                &|req| {
                    assert!(req.fingerprint.is_none());
                    assert!(!req.allow_session_grant);
                    assert!(ApprovalGate::is_hard_redline_request(req));
                },
            )
            .await;
        assert_eq!(d_oauth, ApprovalDecision::Denied);
        assert_eq!(gate.pending_count(), 0);

        // WindowScreenshot is also a hard redline even in trusted workspace
        let d_shot = gate
            .request(
                ApprovalRequest {
                    id: "shot-1".into(),
                    workspace_id: "ws-hr".into(),
                    kind: ApprovalKind::WindowScreenshot,
                    fingerprint: Some(fp),
                    allow_session_grant: true,
                    ..Default::default()
                },
                &|req| {
                    assert!(req.fingerprint.is_none());
                    assert!(!req.allow_session_grant);
                    assert!(ApprovalGate::is_hard_redline_request(req));
                },
            )
            .await;
        assert_eq!(d_shot, ApprovalDecision::ParkedRetry);
        assert_eq!(gate.pending_count(), 1);
        assert_eq!(gate.deny_pending_for_workspace("ws-hr"), 1);
        assert_eq!(gate.pending_count(), 0);
    }

    #[tokio::test]
    async fn sync_workspace_policies_reloads_trust_and_prefixes_after_kill_switch_release() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let mut policies = HashMap::new();
        policies.insert(
            "ws-sync".to_string(),
            crate::config::WorkspaceSafetyPolicy {
                read_only: false,
                auto_approve_readonly_cmds: true,
                auto_approve_normal_writes: true,
                trusted_auto_approve: true,
                full_auto: false,
                first_connected_announced: false,
                allowed_command_prefixes: vec!["npm test".into(), "python evil.py".into()],
            },
        );
        gate.sync_workspace_policies(&policies);
        assert!(gate.is_workspace_trusted("ws-sync"));
        assert_eq!(
            gate.list_allowed_command_prefixes("ws-sync"),
            vec!["npm test"]
        );

        gate.trigger_kill_switch();
        assert!(!gate.is_workspace_trusted("ws-sync"));
        assert!(gate.list_allowed_command_prefixes("ws-sync").is_empty());

        gate.release_kill_switch();
        gate.sync_workspace_policies(&policies);
        assert!(gate.is_workspace_trusted("ws-sync"));
        assert_eq!(
            gate.list_allowed_command_prefixes("ws-sync"),
            vec!["npm test"]
        );
    }

    #[tokio::test]
    async fn fail_closed_blocks_all_bypass_vectors_and_preserves_safe_commands() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        gate.trust_workspace("ws_trusted");

        let blocked_cmds = [
            // 1. Package manager value-taking options & npx variants
            "npm --prefix foo \"exec\" bar",
            "npm --workspace foo \"run\" build",
            "pnpm --filter foo \"exec\" bar",
            "yarn --cwd foo \"run\" build",
            "npm --prefix foo test",
            "pnpm -C foo exec bar",
            "yarn --cwd foo dlx bar",
            "npx vitest",
            "npx --yes cowsay hi",
            "\"npx\" foo",
            "n\\px foo",
            // 2. git leading / high-risk options
            "git --no-pager -c core.sshCommand=evil status",
            "git -C repo -c core.sshCommand=evil status",
            "git --git-dir=.git exec evil",
            "git --work-tree=. status",
            "git --exec-path=/tmp status",
            "git --config-env=GIT_SSH=SSH status",
            "git config core.sshCommand evil",
            // 3. Env var prefix
            "FOO=bar python evil.py",
            "A=1 B=2 node x.js",
            "NODE_OPTIONS=--require=./evil.js npm test",
            "LD_PRELOAD=/tmp/evil.so cargo test",
            // 4. Shell dot-source / call operator / meta-launchers
            ". ./evil.ps1",
            ". evil.sh",
            "source ./evil.sh",
            "& \"C:\\Program Files\\nodejs\\node.exe\" x.js",
            "& ./evil.ps1",
            "call evil.bat",
            "eval \"whoami\"",
            "exec bash",
            "env python evil.py",
            "xargs rm",
            "sudo id",
            "doas id",
            "nohup python evil.py",
            "timeout 5 bash",
            "nice python evil.py",
            "stdbuf -o0 bash",
            "command python evil.py",
            "builtin eval id",
            // 5. Backslash / caret escapes
            "p\\ython evil.py",
            "b\\ash -c id",
            "n\\pm r\\un build",
            "g\\it -c core.sshCommand=evil status",
            "p^ython evil.py",
            "npm r^un build",
            // 6. Unclosed / nested / mixed quotes
            "'\"C:\\Program Files\\nodejs\\node.exe\" evil.js'",
            "'\"C:\\\\Program Files\\\\nodejs\\\\node.exe\" evil.js'",
            "\"bash evil.sh",
            "'python evil.py",
            "\"\"python\" evil.py\"",
            "\"node evil.js",
            "\"powershell evil.ps1",
            "\"C:\\Program Files\\Git\\bin\\git.exe -c core.sshCommand=evil status\"",
            // 7. Chained / mixed vectors
            "git status && FOO=bar python evil.py",
            "npm test; p\\ython evil.py",
            "./evil.ps1",
            "evil.bat",
        ];

        for cmd in blocked_cmds {
            assert_eq!(
                extract_safe_command_prefix(cmd),
                None,
                "must NOT extract safe prefix for bypass payload: {:?}",
                cmd
            );
            let req = ApprovalRequest {
                id: format!("bypass-{}", cmd),
                workspace_id: "ws_trusted".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some(cmd.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(
                is_interpreter_or_high_risk_launcher(&req),
                "is_interpreter_or_high_risk_launcher must return true for: {:?}",
                cmd
            );
            let prompted = Arc::new(AtomicBool::new(false));
            let prompted_flag = Arc::clone(&prompted);
            let dec = gate
                .request(req, &move |_| {
                    prompted_flag.store(true, Ordering::SeqCst);
                })
                .await;
            assert!(
                prompted.load(Ordering::SeqCst),
                "ws_trusted MUST prompt for bypass payload: {:?}",
                cmd
            );
            assert_eq!(
                dec,
                ApprovalDecision::ParkedRetry,
                "ws_trusted MUST NOT auto-approve bypass payload: {:?}",
                cmd
            );
        }

        let allowed_cmds = [
            "npm test",
            "npm test --watch=false",
            "npm --version",
            "cargo test -j 2",
            "git status",
            "git diff",
            "git log -n 5",
            "git branch",
            "git show HEAD",
            "git show HEAD^",
            "\"C:\\Program Files\\Git\\bin\\git.exe\" status",
        ];
        for cmd in allowed_cmds {
            let req = ApprovalRequest {
                id: format!("safe-{}", cmd),
                workspace_id: "ws_trusted".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some(cmd.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(
                !is_interpreter_or_high_risk_launcher(&req),
                "safe command must NOT be blocked: {:?}",
                cmd
            );
            let prompted = Arc::new(AtomicBool::new(false));
            let prompted_flag = Arc::clone(&prompted);
            let dec = gate
                .request(req, &move |_| {
                    prompted_flag.store(true, Ordering::SeqCst);
                })
                .await;
            assert!(
                !prompted.load(Ordering::SeqCst),
                "ws_trusted must auto-approve safe command without prompting: {:?}",
                cmd
            );
            assert!(
                matches!(dec, ApprovalDecision::ApprovedSession { .. }),
                "ws_trusted must return ApprovedSession for safe command {:?}, got {:?}",
                cmd,
                dec
            );
        }

        gate.deny_all_and_clear_passes();
    }

    #[tokio::test]
    async fn r4_fail_closed_blocks_grouping_dollar_dotsource_launchers_and_git_grep_o() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        gate.trust_workspace("ws_trusted");

        let r4_blocked_cmds = [
            // 1. Unquoted subshells / grouping / control flow
            "(python evil.py)",
            "( bash -c id )",
            "(bash -c id)",
            "(powershell -c whoami)",
            "(npm --prefix foo exec bar)",
            "@(python evil.py)",
            "git status && (python evil.py)",
            "git status (python evil.py)",
            "{ python evil.py; }",
            "{python evil.py}",
            "if true; then python evil.py; fi",
            "for i in 1; do python evil.py; done",
            "if (1) { python evil.py }",
            // 2. Mid-word $ expansion & .NET static call
            "p${x}ython evil.py",
            "b${x}ash -c id",
            "n${x}pm run build",
            "g${x}it -c core.sshCommand=evil status",
            "[System.Diagnostics.Process]::Start('python','evil.py')",
            // 3. PowerShell spaceless dot-source / dot-syntax
            ".'python' evil.py",
            ".\"python\" evil.py",
            ".('python') evil.py",
            ".(python evil.py)",
            ".(cmd /c echo x)",
            // 4. Omitted launchers & shell keywords
            "wsl python3 evil.py",
            "wsl bash -c id",
            "time python evil.py",
            "! python evil.py",
            "ssh user@host evil",
            "strace -f python evil.py",
            "ltrace python evil.py",
            "watch -n 1 id",
            "setsid python evil.py",
            "ionice -c 3 python evil.py",
            "taskset -c 0 python evil.py",
            "add-type -TypeDefinition X",
            "start-job -ScriptBlock evil",
            "foreach-object evil",
            "coproc bash -c id",
            // 5. git grep -O / --open-files-in-pager
            "git grep -O \"python evil.py\" main",
            "git grep --open-files-in-pager=\"python evil.py\" main",
            "git grep --open-files-in-pager main",
            "git grep -Ovim main",
        ];

        for cmd in r4_blocked_cmds {
            assert_eq!(
                extract_safe_command_prefix(cmd),
                None,
                "R4 must NOT extract safe prefix for: {:?}",
                cmd
            );
            let req = ApprovalRequest {
                id: format!("r4-bypass-{}", cmd),
                workspace_id: "ws_trusted".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some(cmd.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(
                is_interpreter_or_high_risk_launcher(&req),
                "R4 must detect high-risk launcher/syntax: {:?}",
                cmd
            );
            let prompted = Arc::new(AtomicBool::new(false));
            let prompted_flag = Arc::clone(&prompted);
            let dec = gate
                .request(req, &move |_| {
                    prompted_flag.store(true, Ordering::SeqCst);
                })
                .await;
            assert!(
                prompted.load(Ordering::SeqCst),
                "ws_trusted MUST prompt for R4 bypass payload: {:?}",
                cmd
            );
            assert_eq!(
                dec,
                ApprovalDecision::ParkedRetry,
                "ws_trusted MUST NOT auto-approve R4 bypass payload: {:?}",
                cmd
            );
        }

        let r4_allowed_cmds = [
            "\"C:\\Program Files (x86)\\Git\\bin\\git.exe\" status",
            "git log --grep=\"(fix)\"",
            "git show HEAD^",
            "git diff -Oorderfile",
            "git grep -o pattern src",
            "cargo test -j 2",
            "npm test",
            "git status",
            "git diff",
            "git log",
        ];
        for cmd in r4_allowed_cmds {
            let req = ApprovalRequest {
                id: format!("r4-safe-{}", cmd),
                workspace_id: "ws_trusted".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some(cmd.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(
                !is_interpreter_or_high_risk_launcher(&req),
                "R4 safe command must NOT be blocked: {:?}",
                cmd
            );
            let prompted = Arc::new(AtomicBool::new(false));
            let prompted_flag = Arc::clone(&prompted);
            let dec = gate
                .request(req, &move |_| {
                    prompted_flag.store(true, Ordering::SeqCst);
                })
                .await;
            assert!(
                !prompted.load(Ordering::SeqCst),
                "ws_trusted must auto-approve R4 safe command: {:?}",
                cmd
            );
            assert!(
                matches!(dec, ApprovalDecision::ApprovedSession { .. }),
                "ws_trusted must return ApprovedSession for safe command {:?}, got {:?}",
                cmd,
                dec
            );
        }

        gate.deny_all_and_clear_passes();
    }

    #[tokio::test]
    async fn r5_fail_closed_blocks_all_r4_reviewer_and_challenger_vectors() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        gate.trust_workspace("ws_trusted");

        let r5_blocked_cmds = [
            // 1. Double-quoted $ variable expansion (reviewer_stage2_r4 Finding 1)
            "git grep \"${x}-O\" \"python evil.py\" main",
            "git grep \"${x}--open-files-in-pager=python\" main",
            "git diff \"${x}--ext-diff\"",
            "npm test \"${x}--script-shell=bash\"",
            "git grep \"${x}--open-f=python\" main",
            "npm test \"${x}--userconfig=evil.npmrc\"",
            // 2. Shell redirections > / < & backslash-quote evasion (challenger_stage2_r4 Challenge 2A)
            "echo pwned > evil.ps1",
            "echo pwned > C:\\Users\\Public\\evil.bat",
            "git diff > evil.ps1",
            "git diff >> evil.ps1",
            "git diff 2> evil.ps1",
            "git diff 2>&1",
            "echo \\\" > evil.ps1 \\\"",
            "cat < /etc/passwd",
            // 3. PowerShell aliases / modules / jobs / WMI / file-write launchers (Challenge 1)
            "sal x python; x evil.py",
            "Set-Alias x powershell; x -c whoami",
            "New-Alias x cmd; x /c calc",
            "sajb -FilePath .\\evil.ps1",
            "start-threadjob -ScriptBlock evil",
            "ipmo .\\evil.psm1",
            "Import-Module .\\evil.psm1",
            "iwmi -Class Win32_Process -Name Create -ArgumentList \"python evil.py\"",
            "Invoke-WmiMethod -Class Win32_Process -Name Create -ArgumentList \"cmd /c calc\"",
            "icim -ClassName Win32_Process -MethodName Create",
            "Invoke-CimMethod -ClassName Win32_Process -MethodName Create",
            "echo hi | % iex",
            "echo hi | ? iex",
            "echo hi | where-object iex",
            "echo pwned | tee evil.ps1",
            "echo pwned | tee-object evil.ps1",
            "echo pwned | out-file evil.ps1",
            "set-content evil.ps1 pwned",
            "add-content evil.ps1 pwned",
            "sc evil.ps1 pwned",
            "ac evil.ps1 pwned",
            "new-item evil.ps1",
            "ni evil.ps1",
            // 4. Windows LOLBins + Unix launchers + versioned interpreters (Challenge 3)
            "conhost.exe --headless python evil.py",
            "forfiles /p C:\\Windows\\System32 /m notepad.exe /c \"cmd /c calc\"",
            "wmic process call create \"python evil.py\"",
            "pcalua -a python -c evil.py",
            "schtasks /create /tn x /tr \"python evil.py\" /sc once /st 00:00",
            "wslg python3 evil.py",
            "alias p=python\np evil.py",
            "osascript -e 'do shell script \"id\"'",
            "busybox sh -c id",
            "expect -c 'spawn sh'",
            "tclsh evil.tcl",
            "wish evil.tcl",
            "unshare -r sh -c id",
            "nsenter --all sh -c id",
            "script -q /dev/null sh -c id",
            "rlwrap python evil.py",
            "gdb -ex 'shell id' --batch",
            "lldb -o 'platform shell id' --batch",
            "rsync -e \"sh -c id\" a b",
            "lua5.4 -e 'os.execute(\"id\")'",
            "luajit evil.lua",
            "php8.2 evil.php",
            "php8.2 -r 'system(\"id\")'",
            "node20 evil.js",
            "bash5 -c id",
            "pwsh7 -c id",
            "zsh5 -c id",
            "dash0 -c id",
            "ksh93 -c id",
            "ash1 -c id",
            // 5. git high-risk flags & abbreviations (Challenges 2B, 4, 5)
            "git diff --output=evil.ps1",
            "git diff --output evil.ps1",
            "git show HEAD --output=evil.ps1",
            "git log -n 1 --output=evil.ps1",
            "git diff --outpu=evil.ps1",
            "git grep --open-files=\"python evil.py\" main",
            "git grep --open-files-in-p=\"python evil.py\" main",
            "git grep --open-f=\"python evil.py\" main",
            "git branch --edit-description",
            "git tag -a v1.0",
            "git tag -s v1.0",
            "git tag --annotate v1.0",
            "git tag --sign v1.0",
            "git tag -e v1.0",
            "git tag -a -e -m msg v1.0",
            "git diff --ext-d",
            // 6. npm/pnpm/yarn/bun config & onload script flags (Challenge 5)
            "npm test --userconfig=evil.npmrc",
            "npm test --userconfig evil.npmrc",
            "pnpm test --globalconfig=evil.npmrc",
            "yarn test --onload-script=evil.js",
            "bun test --userconfig=evil.npmrc",
        ];

        for cmd in r5_blocked_cmds {
            assert_eq!(
                extract_safe_command_prefix(cmd),
                None,
                "R5 must NOT extract safe prefix for: {:?}",
                cmd
            );
            let req = ApprovalRequest {
                id: format!("r5-bypass-{}", cmd),
                workspace_id: "ws_trusted".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some(cmd.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(
                is_interpreter_or_high_risk_launcher(&req),
                "R5 must detect high-risk launcher/syntax: {:?}",
                cmd
            );
            let prompted = Arc::new(AtomicBool::new(false));
            let prompted_flag = Arc::clone(&prompted);
            let dec = gate
                .request(req, &move |_| {
                    prompted_flag.store(true, Ordering::SeqCst);
                })
                .await;
            assert!(
                prompted.load(Ordering::SeqCst),
                "ws_trusted MUST prompt for R5 bypass payload: {:?}",
                cmd
            );
            assert_eq!(
                dec,
                ApprovalDecision::ParkedRetry,
                "ws_trusted MUST NOT auto-approve R5 bypass payload: {:?}",
                cmd
            );
        }

        let r5_allowed_cmds = [
            "\"C:\\Program Files (x86)\\Git\\bin\\git.exe\" status",
            "git log --grep=\"(fix)\"",
            "git show HEAD^",
            "git diff -Oorderfile",
            "git grep -o pattern src",
            "cargo test -j 2",
            "npm test",
            "git status",
            "git diff",
            "git log",
            "git branch",
            "git branch -a",
            "git tag",
            "git tag -l",
            "git tag -v v1.0",
            "git tag -a v1.0 -m release",
            "git grep '$HOME' src",
            "ashlar --version",
            "bashful --version",
        ];
        for cmd in r5_allowed_cmds {
            let req = ApprovalRequest {
                id: format!("r5-safe-{}", cmd),
                workspace_id: "ws_trusted".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some(cmd.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(
                !is_interpreter_or_high_risk_launcher(&req),
                "R5 safe command must NOT be blocked: {:?}",
                cmd
            );
            let prompted = Arc::new(AtomicBool::new(false));
            let prompted_flag = Arc::clone(&prompted);
            let dec = gate
                .request(req, &move |_| {
                    prompted_flag.store(true, Ordering::SeqCst);
                })
                .await;
            assert!(
                !prompted.load(Ordering::SeqCst),
                "ws_trusted must auto-approve R5 safe command: {:?}",
                cmd
            );
            assert!(
                matches!(dec, ApprovalDecision::ApprovedSession { .. }),
                "ws_trusted must return ApprovedSession for safe command {:?}, got {:?}",
                cmd,
                dec
            );
        }

        gate.deny_all_and_clear_passes();
    }

    #[tokio::test]
    async fn r6_fail_closed_blocks_all_r5_reviewer_and_challenger_vectors() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        gate.trust_workspace("ws_trusted");

        let r6_blocked_cmds = [
            // R5 Reviewer (8)
            "git grep --op=\"python -c pass\" tauri -- src-tauri/Cargo.toml",
            "git grep --ope=\"python -c pass\" tauri -- src-tauri/Cargo.toml",
            "git grep --open=\"python -c pass\" tauri -- src-tauri/Cargo.toml",
            "git branch --e",
            "git branch --ed",
            "git branch --edit-d",
            "git tag --ed v1.0",
            "git tag -u keyid v1.0",
            // R5 Challenger (36)
            "p\u{201C}y\u{201D}thon evil.py",
            "p\u{2018}y\u{2019}thon evil.py",
            "echo \u{2018}\"\u{2019} > evil.ps1 \u{2018}\"\u{2019}",
            "git diff \u{201C}--output=evil.ps1\u{201D}",
            "git grep \u{201C}-O\u{201D} \u{201C}python evil.py\u{201D} main",
            "npm test \u{201C}--script-shell=bash\u{201D}",
            "g\u{201C}i\u{201D}t -c core.sshCommand=evil status",
            "evil.cmd",
            "./evil.cmd",
            ".\\evil.cmd",
            "si alias:x python; x evil.py",
            "Set-Item alias:x python; x evil.py",
            "ipal aliases.txt; x evil.py",
            "Import-Alias aliases.txt; x evil.py",
            "Invoke-WebRequest http://127.0.0.1:8000/evil.ps1 -OutFile evil.ps1",
            "Invoke-RestMethod http://127.0.0.1:8000/evil.ps1 -OutFile evil.ps1",
            "cpi safe.txt evil.ps1",
            "cp safe.txt evil.ps1",
            "copy safe.txt evil.ps1",
            "Copy-Item safe.txt evil.ps1",
            "mi safe.txt evil.ps1",
            "mv safe.txt evil.ps1",
            "move safe.txt evil.ps1",
            "Move-Item safe.txt evil.ps1",
            "ren safe.txt evil.ps1",
            "rni safe.txt evil.ps1",
            "Rename-Item safe.txt evil.ps1",
            "git branch --edit-desc",
            "git tag --an v1.0",
            "git tag --si v1.0",
            "git tag --local-user=keyid v1.0",
            "npm test --prefix C:\\temp\\evil",
            "pnpm test -C C:\\temp\\evil",
            "yarn test --cwd C:\\temp\\evil",
            // Additional R6 edge-case boundaries
            "C:\\Users\\Public\\evil.cmd",
            "evil.pyz",
            "evil.pyzw",
            "evil.jse",
            "cp safe.txt ../evil.txt",
            "cp safe.txt C:\\Users\\Public\\evil.txt",
            "cp safe.txt /tmp/evil.txt",
            "cp safe.txt ~/.bashrc",
            "cp safe.txt .git/hooks/pre-commit",
            "cp safe.txt .axonignore",
            "cp safe.txt .lingoignore",
            "cp safe.txt alias:x",
            "git tag --local-u keyid v1.0",
            "pnpm test --dir C:\\temp\\evil",
            "npm test --prefix=C:\\temp\\evil",
            "yarn test --cwd=C:\\temp\\evil",
        ];

        for cmd in r6_blocked_cmds {
            assert_eq!(
                extract_safe_command_prefix(cmd),
                None,
                "R6 must NOT extract safe prefix for: {:?}",
                cmd
            );
            let req = ApprovalRequest {
                id: format!("r6-bypass-{}", cmd),
                workspace_id: "ws_trusted".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some(cmd.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(
                is_interpreter_or_high_risk_launcher(&req),
                "R6 must detect high-risk launcher/syntax: {:?}",
                cmd
            );
            let prompted = Arc::new(AtomicBool::new(false));
            let prompted_flag = Arc::clone(&prompted);
            let dec = gate
                .request(req, &move |_| {
                    prompted_flag.store(true, Ordering::SeqCst);
                })
                .await;
            assert!(
                prompted.load(Ordering::SeqCst),
                "ws_trusted MUST prompt for R6 bypass payload: {:?}",
                cmd
            );
            assert_eq!(
                dec,
                ApprovalDecision::ParkedRetry,
                "ws_trusted MUST NOT auto-approve R6 bypass payload: {:?}",
                cmd
            );
        }

        // Copy/move/rename must NEVER produce a safe command prefix even for plain .txt files
        assert_eq!(extract_safe_command_prefix("cp safe.txt backup.txt"), None);
        assert_eq!(extract_safe_command_prefix("mv safe.txt backup.txt"), None);
        assert_eq!(extract_safe_command_prefix("ren safe.txt backup.txt"), None);

        let r6_allowed_cmds = [
            "C:\\tools\\npm.cmd test",
            "NPM.CMD test",
            "git commit -m \"fix \u{2018}bug\u{2019}\"",
            "git tag -u keyid -m release v1.0",
            "npm test --color=always",
            "npm test --coverage",
            "cp safe.txt backup.txt",
        ];
        for cmd in r6_allowed_cmds {
            let req = ApprovalRequest {
                id: format!("r6-safe-{}", cmd),
                workspace_id: "ws_trusted".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some(cmd.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(
                !is_interpreter_or_high_risk_launcher(&req),
                "R6 safe command must NOT be blocked: {:?}",
                cmd
            );
            let prompted = Arc::new(AtomicBool::new(false));
            let prompted_flag = Arc::clone(&prompted);
            let dec = gate
                .request(req, &move |_| {
                    prompted_flag.store(true, Ordering::SeqCst);
                })
                .await;
            assert!(
                !prompted.load(Ordering::SeqCst),
                "ws_trusted must auto-approve R6 safe command: {:?}",
                cmd
            );
            assert!(
                matches!(dec, ApprovalDecision::ApprovedSession { .. }),
                "ws_trusted must return ApprovedSession for safe command {:?}, got {:?}",
                cmd,
                dec
            );
        }

        gate.deny_all_and_clear_passes();
    }

    #[tokio::test]
    async fn r7_fail_closed_blocks_all_r6_reviewer_and_challenger_vectors() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        gate.trust_workspace("ws_trusted");

        let r7_blocked_cmds = [
            // 1. PowerShell low/reversed Unicode quotes (U+201A..U+201F)
            "p\u{201E}y\u{201E}thon evil.py",
            "p\u{201A}y\u{201B}thon evil.py",
            "p\u{201B}y\u{201B}thon evil.py",
            "p\u{201F}y\u{201F}thon evil.py",
            "echo \u{201A}\"\u{201B} > evil.ps1 \u{201A}\"\u{201B}",
            "echo \u{201E}\"\u{201E} > evil.ps1 \u{201E}\"\u{201E}",
            "cp safe.txt \u{201A}evil.ps1\u{201B}",
            "git diff \u{201A}--output=evil.ps1\u{201B}",
            "git diff \u{201E}--output=evil.ps1\u{201E}",
            "npm test \u{201A}--script-shell=bash\u{201B}",
            // 2. .cmd shim strict path rules
            "sub/npm.cmd test",
            "sub/../npm.cmd test",
            "scripts/pnpm.cmd test",
            "scripts/yarn.cmd test",
            "\\\\evil\\share\\npm.cmd test",
            "//evil/share/npm.cmd test",
            "./npm.cmd test",
            "C:\\tools\\..\\evil\\npm.cmd test",
            // 3. PowerShell nal alias
            "nal x python; x evil.py",
            // 4. git tag shortest unambiguous editor prefixes
            "git tag --e v1.0",
            "git tag --a v1.0",
            "git tag --lo keyid v1.0",
            // 5. HIGH_RISK_EXTS additions (.hta, .ts, .mts, .cts)
            "ren safe.txt evil.hta",
            "cp safe.txt evil.hta",
            "cp safe.txt evil.ts",
            "cp safe.txt evil.mts",
            "cp safe.txt evil.cts",
        ];

        for cmd in r7_blocked_cmds {
            assert_eq!(
                extract_safe_command_prefix(cmd),
                None,
                "R7 must NOT extract safe prefix for: {:?}",
                cmd
            );
            let req = ApprovalRequest {
                id: format!("r7-bypass-{}", cmd),
                workspace_id: "ws_trusted".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some(cmd.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(
                is_interpreter_or_high_risk_launcher(&req),
                "R7 must detect high-risk launcher/syntax: {:?}",
                cmd
            );
            let prompted = Arc::new(AtomicBool::new(false));
            let prompted_flag = Arc::clone(&prompted);
            let dec = gate
                .request(req, &move |_| {
                    prompted_flag.store(true, Ordering::SeqCst);
                })
                .await;
            assert!(
                prompted.load(Ordering::SeqCst),
                "ws_trusted MUST prompt for R7 bypass payload: {:?}",
                cmd
            );
            assert_eq!(
                dec,
                ApprovalDecision::ParkedRetry,
                "ws_trusted MUST NOT auto-approve R7 bypass payload: {:?}",
                cmd
            );
        }

        let r7_allowed_cmds = [
            "C:\\tools\\npm.cmd test",
            "NPM.CMD test",
            "git commit -m \"fix \u{2018}bug\u{2019}\"",
            "git tag -l",
            "git tag --list",
            "git tag -v v1.0",
            "git tag -a v1.0 -m release",
            "git tag --a v1.0 -m release",
            "git tag -u keyid -m release v1.0",
            "cp safe.txt backup.txt",
        ];
        for cmd in r7_allowed_cmds {
            let req = ApprovalRequest {
                id: format!("r7-safe-{}", cmd),
                workspace_id: "ws_trusted".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some(cmd.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(
                !is_interpreter_or_high_risk_launcher(&req),
                "R7 safe command must NOT be blocked: {:?}",
                cmd
            );
            let prompted = Arc::new(AtomicBool::new(false));
            let prompted_flag = Arc::clone(&prompted);
            let dec = gate
                .request(req, &move |_| {
                    prompted_flag.store(true, Ordering::SeqCst);
                })
                .await;
            assert!(
                !prompted.load(Ordering::SeqCst),
                "ws_trusted must auto-approve R7 safe command: {:?}",
                cmd
            );
            assert!(
                matches!(dec, ApprovalDecision::ApprovedSession { .. }),
                "ws_trusted must return ApprovedSession for safe command {:?}, got {:?}",
                cmd,
                dec
            );
        }

        gate.deny_all_and_clear_passes();
    }

    #[tokio::test]
    async fn r8_fail_closed_blocks_same_family_mixed_unicode_quotes() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        gate.trust_workspace("ws_trusted");

        let r8_blocked_cmds = [
            "echo 'hi\u{2019} > evil_sq.ps1 \u{2018}x'",
            "echo 'hi\u{201A} > evil_201a.ps1 \u{201B}x'",
            "echo \"hi\u{201D} > evil_dq.ps1 \u{201C}x\"",
            "echo \"hi\u{201E} > evil_201e.ps1 \u{201E}x\"",
            "echo \"hi\u{201F} > evil_201f.ps1 \u{201F}x\"",
            "git diff '--cached\u{2019} --output=evil_git_sq.ps1 \u{2018}HEAD'",
            "git diff \"--cached\u{201D} --output=evil_git_dq.ps1 \u{201C}HEAD\"",
            "npm test '--silent\u{2019} --script-shell=powershell \u{2018}x'",
            "npm test \"--silent\u{201D} --script-shell=powershell \u{201C}x\"",
            "git tag '--force\u{2019} --edit dummy_tag \u{2018}HEAD'",
            "cp safe.txt 'a\u{2019} evil_cp.ps1 \u{2018}b'",
        ];

        for cmd in r8_blocked_cmds {
            assert_eq!(
                extract_safe_command_prefix(cmd),
                None,
                "R8 must NOT extract safe prefix for: {:?}",
                cmd
            );
            let req = ApprovalRequest {
                id: format!("r8-bypass-{}", cmd),
                workspace_id: "ws_trusted".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some(cmd.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(
                is_interpreter_or_high_risk_launcher(&req),
                "R8 must detect same-family mixed Unicode quotes: {:?}",
                cmd
            );
            let prompted = Arc::new(AtomicBool::new(false));
            let prompted_flag = Arc::clone(&prompted);
            let dec = gate
                .request(req, &move |_| {
                    prompted_flag.store(true, Ordering::SeqCst);
                })
                .await;
            assert!(
                prompted.load(Ordering::SeqCst),
                "ws_trusted MUST prompt for R8 bypass payload: {:?}",
                cmd
            );
            assert_eq!(
                dec,
                ApprovalDecision::ParkedRetry,
                "ws_trusted MUST NOT auto-approve R8 bypass payload: {:?}",
                cmd
            );
        }

        let r8_allowed_cmds = [
            "git commit -m \"fix \u{2018}bug\u{2019}\"",
            "git commit -m \"fix 'bug'\"",
            "echo 'hello \u{201C}world\u{201D}'",
        ];
        for cmd in r8_allowed_cmds {
            let req = ApprovalRequest {
                id: format!("r8-safe-{}", cmd),
                workspace_id: "ws_trusted".into(),
                kind: ApprovalKind::Command(RiskLevel::Yellow),
                verified_facts: VerifiedApprovalFacts {
                    raw_command: Some(cmd.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(
                !is_interpreter_or_high_risk_launcher(&req),
                "R8 safe command must NOT be blocked: {:?}",
                cmd
            );
            let prompted = Arc::new(AtomicBool::new(false));
            let prompted_flag = Arc::clone(&prompted);
            let dec = gate
                .request(req, &move |_| {
                    prompted_flag.store(true, Ordering::SeqCst);
                })
                .await;
            assert!(
                !prompted.load(Ordering::SeqCst),
                "ws_trusted must auto-approve R8 safe command: {:?}",
                cmd
            );
            assert!(
                matches!(dec, ApprovalDecision::ApprovedSession { .. }),
                "ws_trusted must return ApprovedSession for safe command {:?}, got {:?}",
                cmd,
                dec
            );
        }

        gate.deny_all_and_clear_passes();
    }

    #[tokio::test]
    async fn allow_similar_prefix_never_grants_yellow_command_session_whitelist_even_with_remember_true() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(40),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let g1 = gate.clone();
        // Simulate even a legacy/buggy caller passing remember_session=true alongside allow_similar_prefix.
        let d1 = gate
            .request(
                ApprovalRequest {
                    id: "sim-cargo-1".into(),
                    workspace_id: "ws-sim".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    allow_session_grant: true,
                    verified_facts: VerifiedApprovalFacts {
                        raw_command: Some("cargo check".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &move |r| {
                    assert_eq!(r.allow_similar_prefix.as_deref(), Some("cargo check"));
                    assert!(g1.resolve_with_prefix(
                        &r.id,
                        true,
                        true,
                        false,
                        Some("cargo check".into()),
                        None
                    ));
                },
            )
            .await;
        assert!(matches!(d1, ApprovalDecision::ApprovedSession { .. }));
        assert_eq!(
            gate.list_allowed_command_prefixes("ws-sim"),
            vec!["cargo check"]
        );

        // Same 2-word prefix ("cargo check --all-targets") MUST auto-approve with zero prompt.
        let d2 = gate
            .request(
                ApprovalRequest {
                    id: "sim-cargo-2".into(),
                    workspace_id: "ws-sim".into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    verified_facts: VerifiedApprovalFacts {
                        raw_command: Some("cargo check --all-targets".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &|_| panic!("same safe prefix cargo check must auto-approve"),
            )
            .await;
        assert!(matches!(d2, ApprovalDecision::ApprovedSession { .. }));

        // Different Command(Yellow) prefixes ("git status", "echo hi") MUST STILL PROMPT!
        for (id, cmd) in [("diff-git", "git status"), ("diff-echo", "echo hi")] {
            let prompted = Arc::new(AtomicBool::new(false));
            let prompted_flag = Arc::clone(&prompted);
            let dec = gate
                .request(
                    ApprovalRequest {
                        id: id.into(),
                        workspace_id: "ws-sim".into(),
                        kind: ApprovalKind::Command(RiskLevel::Yellow),
                        allow_session_grant: true,
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some(cmd.into()),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    &move |_| {
                        prompted_flag.store(true, Ordering::SeqCst);
                    },
                )
                .await;
            assert!(
                prompted.load(Ordering::SeqCst),
                "unrelated Command(Yellow) `{}` must STILL prompt after allow_similar(cargo check)",
                cmd
            );
            assert_eq!(
                dec,
                ApprovalDecision::ParkedRetry,
                "unrelated Command(Yellow) `{}` must NOT be auto-approved via session_grants",
                cmd
            );
        }

        gate.deny_all_and_clear_passes();
    }

    #[tokio::test]
    async fn full_auto_drains_queued_interpreters_and_scripts_and_blocks_absolute_redlines() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(25),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let ws = "ws-full-auto";

        // 1. Before full_auto, queued Command(Yellow) (node/python/powershell) & workspace ScriptWrite stay pending.
        let gate_q1 = gate.clone();
        let h_node = tokio::spawn(async move {
            gate_q1
                .request(
                    ApprovalRequest {
                        id: "q-node".into(),
                        workspace_id: ws.into(),
                        kind: ApprovalKind::Command(RiskLevel::Yellow),
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some("node index.js".into()),
                            risk_level: RiskLevel::Yellow,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await
        });
        let gate_q2 = gate.clone();
        let h_py = tokio::spawn(async move {
            gate_q2
                .request(
                    ApprovalRequest {
                        id: "q-py".into(),
                        workspace_id: ws.into(),
                        kind: ApprovalKind::Command(RiskLevel::Yellow),
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some("python script.py".into()),
                            risk_level: RiskLevel::Yellow,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await
        });
        let gate_q3 = gate.clone();
        let h_script = tokio::spawn(async move {
            gate_q3
                .request_with_target(
                    ApprovalRequest {
                        id: "q-script".into(),
                        workspace_id: ws.into(),
                        kind: ApprovalKind::ScriptWrite,
                        allow_session_grant: true,
                        verified_facts: VerifiedApprovalFacts {
                            risk_level: RiskLevel::Yellow,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    Some(PathBuf::from("C:/proj/scripts/build.sh")),
                    &|_| {},
                )
                .await
        });

        // Also queue an absolute redline (Command(Red)) in the same workspace; it must NOT be drained.
        let gate_red = gate.clone();
        let h_red_q = tokio::spawn(async move {
            gate_red
                .request(
                    ApprovalRequest {
                        id: "q-red".into(),
                        workspace_id: ws.into(),
                        kind: ApprovalKind::Command(RiskLevel::Red),
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some("rm -rf /".into()),
                            risk_level: RiskLevel::Red,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await
        });

        // Wait briefly until all 4 are queued in pending
        for _ in 0..40 {
            if gate.pending_count() == 4 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(gate.pending_count(), 4);

        // Resolving an absolute redline via resolve_with_full_auto MUST be rejected.
        assert!(!gate.resolve_with_full_auto("q-red", true));
        assert!(!gate.is_workspace_full_auto(ws));
        assert_eq!(gate.pending_count(), 4);

        // Resolving q-node via resolve_with_full_auto enables full_auto and drains q-py & q-script, leaving q-red.
        assert!(gate.resolve_with_full_auto("q-node", true));
        assert!(gate.is_workspace_full_auto(ws));
        assert!(gate.is_workspace_trusted(ws));
        assert_eq!(gate.pending_count(), 1);
        assert_eq!(
            gate.next_pending_request().map(|r| r.id),
            Some("q-red".to_string())
        );

        assert!(matches!(
            h_node.await.unwrap(),
            ApprovalDecision::ApprovedSession { .. }
        ));
        assert!(matches!(
            h_py.await.unwrap(),
            ApprovalDecision::ApprovedSession { .. }
        ));
        assert!(matches!(
            h_script.await.unwrap(),
            ApprovalDecision::ApprovedSession { .. }
        ));
        // Parked/pending red command resolves to ParkedRetry after 25ms
        assert_eq!(h_red_q.await.unwrap(), ApprovalDecision::ParkedRetry);
        gate.deny_pending_for_workspace(ws);

        // 2. Subsequent Yellow commands (node/python/powershell/cmd/bash/git/npm/cargo), ScriptWrite, FileWrite, BinaryWrite auto-approve with ZERO sink calls.
        use std::sync::atomic::AtomicUsize;
        let sink_calls = Arc::new(AtomicUsize::new(0));
        for (idx, cmd) in [
            "node -e \"console.log(1)\"",
            "python -c \"print(1)\"",
            "powershell -Command Get-Date",
            "cmd /c dir",
            "bash ./dev.sh",
            "git status",
            "npm run build",
            "cargo test",
        ]
        .iter()
        .enumerate()
        {
            let sc = Arc::clone(&sink_calls);
            let dec = gate
                .request(
                    ApprovalRequest {
                        id: format!("fa-cmd-{idx}"),
                        workspace_id: ws.into(),
                        kind: ApprovalKind::Command(RiskLevel::Yellow),
                        allow_session_grant: false,
                        verified_facts: VerifiedApprovalFacts {
                            raw_command: Some((*cmd).into()),
                            risk_level: RiskLevel::Yellow,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    &move |_| {
                        sc.fetch_add(1, Ordering::SeqCst);
                    },
                )
                .await;
            assert!(
                matches!(dec, ApprovalDecision::ApprovedSession { .. }),
                "full_auto must auto-approve `{cmd}`"
            );
        }

        let sc_script = Arc::clone(&sink_calls);
        let dec_script = gate
            .request_with_target(
                ApprovalRequest {
                    id: "fa-script".into(),
                    workspace_id: ws.into(),
                    kind: ApprovalKind::ScriptWrite,
                    allow_session_grant: true,
                    verified_facts: VerifiedApprovalFacts {
                        risk_level: RiskLevel::Yellow,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                Some(PathBuf::from("C:/proj/dev.ps1")),
                &move |_| {
                    sc_script.fetch_add(1, Ordering::SeqCst);
                },
            )
            .await;
        assert!(matches!(dec_script, ApprovalDecision::ApprovedSession { .. }));

        let sc_bin = Arc::clone(&sink_calls);
        let dec_bin = gate
            .request_with_target(
                ApprovalRequest {
                    id: "fa-bin".into(),
                    workspace_id: ws.into(),
                    kind: ApprovalKind::BinaryWrite { chunk_token: None },
                    verified_facts: VerifiedApprovalFacts {
                        risk_level: RiskLevel::Yellow,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                Some(PathBuf::from("C:/proj/assets/logo.png")),
                &move |_| {
                    sc_bin.fetch_add(1, Ordering::SeqCst);
                },
            )
            .await;
        assert!(matches!(
            dec_bin,
            ApprovalDecision::ApprovedSession {
                chunk_token: Some(_)
            }
        ));
        assert_eq!(sink_calls.load(Ordering::SeqCst), 0);

        // 3. Absolute redlines STILL prompt and are NEVER auto-approved under full_auto.
        let red_cases: Vec<(ApprovalRequest, Option<PathBuf>, &str)> = vec![
            (
                ApprovalRequest {
                    id: "red-cmd".into(),
                    workspace_id: ws.into(),
                    kind: ApprovalKind::Command(RiskLevel::Red),
                    verified_facts: VerifiedApprovalFacts {
                        raw_command: Some("format C:".into()),
                        risk_level: RiskLevel::Red,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                None,
                "Command(Red)",
            ),
            (
                ApprovalRequest {
                    id: "red-oauth".into(),
                    workspace_id: ws.into(),
                    kind: ApprovalKind::OAuthPairing,
                    ..Default::default()
                },
                None,
                "OAuthPairing",
            ),
            (
                ApprovalRequest {
                    id: "red-phone".into(),
                    workspace_id: ws.into(),
                    kind: ApprovalKind::PhoneSensitive("sms".into()),
                    ..Default::default()
                },
                None,
                "PhoneSensitive",
            ),
            (
                ApprovalRequest {
                    id: "red-shot".into(),
                    workspace_id: ws.into(),
                    kind: ApprovalKind::WindowScreenshot,
                    ..Default::default()
                },
                None,
                "WindowScreenshot",
            ),
            (
                ApprovalRequest {
                    id: "red-axon".into(),
                    workspace_id: ws.into(),
                    kind: ApprovalKind::ScriptWrite,
                    verified_facts: VerifiedApprovalFacts {
                        risk_level: RiskLevel::Red,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                Some(PathBuf::from("C:/proj/.axon/rules.md")),
                "PathGuard::is_axon_config",
            ),
            (
                ApprovalRequest {
                    id: "red-lingo-compat".into(),
                    workspace_id: ws.into(),
                    kind: ApprovalKind::ScriptWrite,
                    verified_facts: VerifiedApprovalFacts {
                        risk_level: RiskLevel::Red,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                Some(PathBuf::from("C:/proj/.lingo/rules.md")),
                "PathGuard::is_axon_config(legacy .lingo)",
            ),
            (
                ApprovalRequest {
                    id: "red-hook".into(),
                    workspace_id: ws.into(),
                    kind: ApprovalKind::ScriptWrite,
                    verified_facts: VerifiedApprovalFacts {
                        risk_level: RiskLevel::Yellow,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                Some(PathBuf::from("C:/proj/.git/hooks/pre-commit")),
                ".git/hooks",
            ),
        ];

        for (req, tpath, label) in red_cases {
            let prompted = Arc::new(AtomicBool::new(false));
            let pf = Arc::clone(&prompted);
            let dec = gate
                .request_with_target(req, tpath, &move |_| {
                    pf.store(true, Ordering::SeqCst);
                })
                .await;
            assert!(prompted.load(Ordering::SeqCst), "{label} must prompt even in full_auto");
            assert_ne!(
                dec,
                ApprovalDecision::ApprovedOnce,
                "{label} must NOT auto-approve in full_auto"
            );
            assert!(
                !matches!(dec, ApprovalDecision::ApprovedSession { .. }),
                "{label} must NOT session-approve in full_auto"
            );
        }
        gate.deny_pending_for_workspace(ws);

        // 4. revoke_workspace_trust MUST also clear full_auto.
        gate.revoke_workspace_trust(ws);
        assert!(!gate.is_workspace_full_auto(ws));
        assert!(!gate.is_workspace_trusted(ws));

        let prompted_after_revoke = Arc::new(AtomicBool::new(false));
        let par = Arc::clone(&prompted_after_revoke);
        let dec_after_revoke = gate
            .request(
                ApprovalRequest {
                    id: "after-revoke".into(),
                    workspace_id: ws.into(),
                    kind: ApprovalKind::Command(RiskLevel::Yellow),
                    verified_facts: VerifiedApprovalFacts {
                        raw_command: Some("node -v".into()),
                        risk_level: RiskLevel::Yellow,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                &move |_| {
                    par.store(true, Ordering::SeqCst);
                },
            )
            .await;
        assert!(prompted_after_revoke.load(Ordering::SeqCst));
        assert_eq!(dec_after_revoke, ApprovalDecision::ParkedRetry);
        gate.deny_all_and_clear_passes();

        // 5. sync_workspace_policies respects read_only (blocks full_auto) and restores full_auto when writable.
        let mut policies = HashMap::new();
        policies.insert(
            ws.to_string(),
            crate::config::WorkspaceSafetyPolicy {
                read_only: true,
                full_auto: true,
                trusted_auto_approve: true,
                ..Default::default()
            },
        );
        gate.sync_workspace_policies(&policies);
        assert!(!gate.is_workspace_full_auto(ws));
        assert!(!gate.is_workspace_trusted(ws));

        policies.get_mut(ws).unwrap().read_only = false;
        gate.sync_workspace_policies(&policies);
        assert!(gate.is_workspace_full_auto(ws));
        assert!(gate.is_workspace_trusted(ws));

        // 6. FileWrite / Delete / Move targeting .axon / .lingo, .git/hooks (including `..` traversal), or RiskLevel::Red
        // MUST NEVER fall back to `ws_trusted` / `kind_granted` under full_auto or trusted_workspace!
        for (idx, (kind, tpath, risk)) in [
            (
                ApprovalKind::FileWrite,
                Some(PathBuf::from("C:/proj/.git/sub/../hooks/post-checkout")),
                RiskLevel::Yellow,
            ),
            (
                ApprovalKind::Delete,
                Some(PathBuf::from("C:/proj/.axon/sub/../ignore")),
                RiskLevel::Yellow,
            ),
            (
                ApprovalKind::Move,
                Some(PathBuf::from(r"C:\proj\sub\..\.lingo\rules.md")),
                RiskLevel::Yellow,
            ),
            (
                ApprovalKind::FileWrite,
                Some(PathBuf::from("C:/proj/normal.txt")),
                RiskLevel::Red,
            ),
            (
                ApprovalKind::Delete,
                Some(PathBuf::from("C:/proj/normal.txt")),
                RiskLevel::Red,
            ),
            (
                ApprovalKind::Move,
                Some(PathBuf::from("C:/proj/normal.txt")),
                RiskLevel::Red,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let prompted = Arc::new(AtomicBool::new(false));
            let pf = Arc::clone(&prompted);
            let dec = gate
                .request_with_target(
                    ApprovalRequest {
                        id: format!("abs-noncmd-{idx}"),
                        workspace_id: ws.into(),
                        kind,
                        allow_session_grant: true,
                        verified_facts: VerifiedApprovalFacts {
                            risk_level: risk,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    tpath,
                    &move |_| {
                        pf.store(true, Ordering::SeqCst);
                    },
                )
                .await;
            assert!(
                prompted.load(Ordering::SeqCst),
                "non-Command absolute redline case #{idx} must prompt even with full_auto + trusted"
            );
            assert_eq!(dec, ApprovalDecision::ParkedRetry);
        }
        gate.deny_all_and_clear_passes();
    }

    #[tokio::test]
    async fn plan_approval_receipt_issues_once_and_rejects_replay_expiry_edit_revoke_and_kill_switch() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_millis(200),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        gate.set_workspace_full_auto("ws-plan", true);
        gate.trust_workspace("ws-plan");

        let digest = [0x42u8; 32];
        let now = current_unix_ms_i64();
        let binding = PlanApprovalBinding {
            plan_id: "plan-1".into(),
            plan_digest: digest,
            instance_id: "inst-a".into(),
            epoch: 3,
            expires_at_unix_ms: now + 60_000,
        };

        // 1. Even under full_auto + trusted workspace, plan approval MUST prompt and ignore full_auto
        let g1 = gate.clone();
        let b1 = binding.clone();
        let h = tokio::spawn(async move {
            g1.request_plan_approval(
                ApprovalRequest {
                    id: "req-1".into(),
                    workspace_id: "ws-plan".into(),
                    kind: ApprovalKind::FileWrite,
                    allow_session_grant: true,
                    ..Default::default()
                },
                b1,
                Duration::from_secs(2),
                &|_| {},
            )
            .await
        });

        for _ in 0..40 {
            if gate.pending_count() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(gate.pending_count(), 1);
        assert!(!gate.resolve_with_full_auto("req-1", true));
        assert!(gate.resolve_with_prefix_checked("req-1", true, true, true, None, None).unwrap());
        assert_eq!(h.await.unwrap(), ApprovalDecision::ApprovedOnce);

        // Consume once -> succeeds; second consume -> MissingOrAlreadyConsumed (no replay)
        let receipt = gate
            .consume_plan_receipt("req-1", "plan-1", &digest, "inst-a", 3, now + 100)
            .expect("first consume succeeds");
        assert_eq!(receipt.request_id, "req-1");
        assert_eq!(
            gate.consume_plan_receipt("req-1", "plan-1", &digest, "inst-a", 3, now + 100),
            Err(PlanReceiptError::MissingOrAlreadyConsumed)
        );

        // 2. Digest mismatch consumes and rejects
        let g2 = gate.clone();
        let b2 = binding.clone();
        let h2 = tokio::spawn(async move {
            g2.request_plan_approval(
                ApprovalRequest {
                    id: "req-2".into(),
                    workspace_id: "ws-plan".into(),
                    kind: ApprovalKind::FileWrite,
                    ..Default::default()
                },
                b2,
                Duration::from_secs(2),
                &|_| {},
            )
            .await
        });
        for _ in 0..40 {
            if gate.pending_count() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(gate.resolve("req-2", true, false));
        assert_eq!(h2.await.unwrap(), ApprovalDecision::ApprovedOnce);
        let bad_digest = [0x99u8; 32];
        assert_eq!(
            gate.consume_plan_receipt("req-2", "plan-1", &bad_digest, "inst-a", 3, now + 100),
            Err(PlanReceiptError::DigestMismatch)
        );

        // 3. Permission epoch revocation invalidates previously approved receipt
        let g3 = gate.clone();
        let b3 = binding.clone();
        let h3 = tokio::spawn(async move {
            g3.request_plan_approval(
                ApprovalRequest {
                    id: "req-3".into(),
                    workspace_id: "ws-plan".into(),
                    kind: ApprovalKind::FileWrite,
                    ..Default::default()
                },
                b3,
                Duration::from_secs(2),
                &|_| {},
            )
            .await
        });
        for _ in 0..40 {
            if gate.pending_count() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(gate.resolve("req-3", true, false));
        assert_eq!(h3.await.unwrap(), ApprovalDecision::ApprovedOnce);
        gate.bump_permission_epoch();
        assert_eq!(
            gate.consume_plan_receipt("req-3", "plan-1", &digest, "inst-a", 3, now + 100),
            Err(PlanReceiptError::MissingOrAlreadyConsumed)
        );

        // 4. Edited command on plan approval is rejected without issuing receipt
        let g4 = gate.clone();
        let b4 = binding.clone();
        let h4 = tokio::spawn(async move {
            g4.request_plan_approval(
                ApprovalRequest {
                    id: "req-4".into(),
                    workspace_id: "ws-plan".into(),
                    kind: ApprovalKind::FileWrite,
                    ..Default::default()
                },
                b4,
                Duration::from_secs(2),
                &|_| {},
            )
            .await
        });
        for _ in 0..40 {
            if gate.pending_count() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(gate
            .resolve_with_prefix_checked("req-4", true, false, false, None, Some("edited".into()))
            .is_err());
        assert_eq!(h4.await.unwrap(), ApprovalDecision::Denied);
        assert_eq!(
            gate.consume_plan_receipt("req-4", "plan-1", &digest, "inst-a", 3, now + 100),
            Err(PlanReceiptError::MissingOrAlreadyConsumed)
        );

        // 5. Expiry rejects at consume time
        let g5 = gate.clone();
        let b5 = PlanApprovalBinding {
            plan_id: "plan-5".into(),
            plan_digest: digest,
            instance_id: "inst-a".into(),
            epoch: 3,
            expires_at_unix_ms: now + 5_000,
        };
        let h5 = tokio::spawn(async move {
            g5.request_plan_approval(
                ApprovalRequest {
                    id: "req-5".into(),
                    workspace_id: "ws-plan".into(),
                    kind: ApprovalKind::FileWrite,
                    ..Default::default()
                },
                b5,
                Duration::from_secs(2),
                &|_| {},
            )
            .await
        });
        for _ in 0..40 {
            if gate.pending_count() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(gate.resolve("req-5", true, false));
        assert_eq!(h5.await.unwrap(), ApprovalDecision::ApprovedOnce);
        assert_eq!(
            gate.consume_plan_receipt("req-5", "plan-5", &digest, "inst-a", 3, now + 6_000),
            Err(PlanReceiptError::Expired)
        );

        // 6. Kill switch clears pending/receipts and rejects consume
        let g6 = gate.clone();
        let b6 = binding.clone();
        let h6 = tokio::spawn(async move {
            g6.request_plan_approval(
                ApprovalRequest {
                    id: "req-6".into(),
                    workspace_id: "ws-plan".into(),
                    kind: ApprovalKind::FileWrite,
                    ..Default::default()
                },
                b6,
                Duration::from_secs(2),
                &|_| {},
            )
            .await
        });
        for _ in 0..40 {
            if gate.pending_count() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(gate.resolve("req-6", true, false));
        assert_eq!(h6.await.unwrap(), ApprovalDecision::ApprovedOnce);
        gate.trigger_kill_switch();
        assert_eq!(
            gate.consume_plan_receipt("req-6", "plan-1", &digest, "inst-a", 3, now + 100),
            Err(PlanReceiptError::KillSwitched)
        );
    }

    #[tokio::test]
    async fn concurrent_same_workspace_mutation_escalates_trusted_workspace_to_approval() {
        let gate = ApprovalGate::new_for_test(
            Duration::from_secs(2),
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        // Trust workspace via normal session grant
        let first_id = "seed-trust".to_string();
        let g_seed = gate.clone();
        let h_seed = tokio::spawn(async move {
            g_seed
                .request(
                    ApprovalRequest {
                        id: first_id,
                        workspace_id: "ws-conc".into(),
                        kind: ApprovalKind::FileWrite,
                        allow_session_grant: true,
                        ..Default::default()
                    },
                    &|_| {},
                )
                .await
        });
        for _ in 0..40 {
            if gate.pending_count() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(gate.resolve_with_options("seed-trust", true, true, true, None));
        assert!(matches!(
            h_seed.await.unwrap(),
            ApprovalDecision::ApprovedSession { .. }
        ));

        // 1. Sequential mutation in trusted workspace still auto-approves cleanly
        {
            let scope1 = gate.enter_mutating_scope("ws-conc", "edit_file");
            assert!(!scope1.has_overlap());
            let dec = gate
                .request_with_target_and_scope(
                    ApprovalRequest {
                        id: "seq-1".into(),
                        workspace_id: "ws-conc".into(),
                        kind: ApprovalKind::FileWrite,
                        allow_session_grant: true,
                        ..Default::default()
                    },
                    None,
                    Some(scope1.slot_id()),
                    &|_| {},
                )
                .await;
            assert!(matches!(dec, ApprovalDecision::ApprovedSession { .. }));
        }

        // 2. Concurrent mutation while another mutation is in-flight escalates to manual approval with warning
        let scope_a = gate.enter_mutating_scope("ws-conc", "write_file");
        let scope_b = gate.enter_mutating_scope("ws-conc", "edit_file");
        assert!(scope_b.has_overlap());
        assert_eq!(scope_b.overlap_tools(), &["write_file".to_string()]);

        let captured_reason = Arc::new(Mutex::new(String::new()));
        let captured_c = Arc::clone(&captured_reason);
        let g_conc = gate.clone();
        let slot_b = scope_b.slot_id();
        let h_conc = tokio::spawn(async move {
            g_conc
                .request_with_target_and_scope(
                    ApprovalRequest {
                        id: "conc-2".into(),
                        workspace_id: "ws-conc".into(),
                        kind: ApprovalKind::FileWrite,
                        allow_session_grant: true,
                        verified_facts: VerifiedApprovalFacts {
                            risk_reason: "修改文件内容".into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    None,
                    Some(slot_b),
                    &move |req| {
                        *captured_c.lock().unwrap() = req.verified_facts.risk_reason.clone();
                    },
                )
                .await
        });
        for _ in 0..40 {
            if gate.pending_count() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(
            gate.pending_count(),
            1,
            "concurrent mutation must NOT silently auto-approve under trusted workspace"
        );
        let reason_text = captured_reason.lock().unwrap().clone();
        assert!(
            reason_text.contains(CONCURRENT_MUTATION_WARNING) && reason_text.contains("write_file"),
            "unexpected escalated risk_reason: {}",
            reason_text
        );
        assert!(gate.resolve("conc-2", true, false));
        assert_eq!(h_conc.await.unwrap(), ApprovalDecision::ApprovedOnce);
        drop(scope_b);
        drop(scope_a);

        // 3. Explicit full_auto workspace still respects user's full-auto choice without nagging
        gate.set_workspace_full_auto("ws-conc", true);
        let scope_fa1 = gate.enter_mutating_scope("ws-conc", "write_file");
        let scope_fa2 = gate.enter_mutating_scope("ws-conc", "edit_file");
        let dec_fa = gate
            .request_with_target_and_scope(
                ApprovalRequest {
                    id: "fa-conc".into(),
                    workspace_id: "ws-conc".into(),
                    kind: ApprovalKind::FileWrite,
                    ..Default::default()
                },
                None,
                Some(scope_fa2.slot_id()),
                &|_| {},
            )
            .await;
        assert!(matches!(dec_fa, ApprovalDecision::ApprovedSession { .. }));
        drop(scope_fa2);
        drop(scope_fa1);
    }
}
