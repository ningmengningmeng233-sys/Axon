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
#[path = "approval_tests.rs"]
mod tests;
