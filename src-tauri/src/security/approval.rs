use crate::config::generate_mcp_token_192bit;
use crate::security::cmd_guard::RiskLevel;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

pub const DEFAULT_PARK_AFTER: Duration = Duration::from_secs(50);
pub const DEFAULT_REMIND_AFTER: Duration = Duration::from_secs(600);
pub const DEFAULT_PASS_TTL: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApprovalKind {
    FileWrite,
    ScriptWrite,
    BinaryWrite { chunk_token: Option<String> },
    Delete,
    Move,
    Command(RiskLevel),
    PhoneSensitive(String),
}

impl Default for ApprovalKind {
    fn default() -> Self {
        Self::FileWrite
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

struct PendingEntry {
    request: ApprovalRequest,
    workspace_id: String,
    kind: ApprovalKind,
    allow_session_grant: bool,
    target_path: Option<PathBuf>,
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
    // (workspace_id, normalized_target_path) -> valid chunk_token
    binary_chunks: HashMap<(String, String), String>,
    one_time_passes: HashMap<ApprovalFingerprint, OneTimePass>,
    reminder_sink: Option<ReminderSinkFn>,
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
                binary_chunks: HashMap::new(),
                one_time_passes: HashMap::new(),
                reminder_sink: None,
            })),
        }
    }

    fn build_with_env(park: Duration, remind: Duration, ttl: Duration) -> Self {
        let park_after = apply_test_duration_override("LINGOHUB_APPROVAL_PARK_MS", park);
        let remind_after = apply_test_duration_override("LINGOHUB_APPROVAL_REMIND_MS", remind);
        let pass_ttl = apply_test_duration_override("LINGOHUB_APPROVAL_PASS_TTL_MS", ttl);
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

    pub async fn request_with_target(
        &self,
        mut req: ApprovalRequest,
        target_path: Option<PathBuf>,
        sink: &(dyn Fn(&ApprovalRequest) + Send + Sync),
    ) -> ApprovalDecision {
        if self.kill_switched.load(Ordering::SeqCst) {
            return ApprovalDecision::KillSwitched;
        }

        let hard_redline = Self::is_hard_redline(&req.kind, target_path.as_deref());
        let never_session_grant = hard_redline;
        if never_session_grant {
            req.allow_session_grant = false;
        }

        let (tx, rx) = oneshot::channel();
        let (wait_id, is_new_entry) = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if self.kill_switched.load(Ordering::SeqCst) {
                return ApprovalDecision::KillSwitched;
            }

            let now = Instant::now();
            guard.one_time_passes.retain(|_, p| p.expires_at > now);

            if let Some(ref fp) = req.fingerprint {
                if let Some(pass) = guard.one_time_passes.remove(fp) {
                    if let Some(edited) = pass.edited_command {
                        return ApprovalDecision::ApprovedEdited {
                            edited_command: edited,
                        };
                    }
                    if !hard_redline && matches!(req.kind, ApprovalKind::BinaryWrite { .. }) {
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

            let ws_trusted = !hard_redline && guard.trusted_workspaces.contains(&req.workspace_id);
            let kind_granted = !never_session_grant
                && Self::session_grant_key(&req.workspace_id, &req.kind)
                    .is_some_and(|k| guard.session_grants.contains(&k));
            if ws_trusted || kind_granted {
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

            let existing_id = req.fingerprint.as_ref().and_then(|fp| {
                guard
                    .pending
                    .iter()
                    .find(|(_, e)| e.fingerprint_matches(fp) && (!matches!(req.kind, ApprovalKind::PhoneSensitive(_)) || e.parked))
                    .map(|(id, _)| id.clone())
            });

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
            if tokio::runtime::Handle::try_current().is_ok() {
                let gate_rem = self.clone();
                let req_id_rem = wait_id.clone();
                let remind_after = self.remind_after;
                tokio::spawn(async move {
                    tokio::time::sleep(remind_after).await;
                    gate_rem.maybe_emit_10m_reminder(&req_id_rem);
                });
            }
        }

        let wait_res = tokio::time::timeout(self.park_after, rx).await;
        match wait_res {
            Ok(Ok(decision)) => decision,
            Ok(Err(_)) => ApprovalDecision::Denied,
            Err(_) => {
                let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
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
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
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

        let cleaned_edit = edited_command
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let mut cascade_ws: Option<String> = None;
        let decision = if !approved {
            ApprovalDecision::Denied
        } else if let (ApprovalKind::Command(_), Some(cmd)) = (&entry.kind, cleaned_edit) {
            ApprovalDecision::ApprovedEdited {
                edited_command: cmd,
            }
        } else {
            let never_auto = Self::is_hard_redline(&entry.kind, entry.target_path.as_deref());
            let can_remember = remember_session && entry.allow_session_grant && !never_auto;
            // Remember-session only trusts the specific operation kind; full workspace trust requires explicit confirmation.
            let can_trust_ws =
                trust_workspace && !Self::is_never_auto_trusted(&entry.kind) && !never_auto;

            if can_trust_ws {
                guard.trusted_workspaces.insert(entry.workspace_id.clone());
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
                _ if can_trust_ws || can_remember => {
                    if can_remember {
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
        if approved && (entry.parked || send_failed_or_parked) {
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
        true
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
        guard.session_grants.retain(|k| match k {
            SessionGrantKey::FileWrite(ws)
            | SessionGrantKey::Move(ws)
            | SessionGrantKey::Delete(ws)
            | SessionGrantKey::BinaryWrite(ws)
            | SessionGrantKey::YellowCommand(ws) => ws != workspace_id,
        });
    }

    pub fn is_workspace_trusted(&self, workspace_id: &str) -> bool {
        if self.kill_switched.load(Ordering::SeqCst) {
            return false;
        }
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.trusted_workspaces.contains(workspace_id)
    }

    fn drain_auto_approved_pending(guard: &mut GateInner, workspace_id: &str) {
        let ws_trusted = guard.trusted_workspaces.contains(workspace_id);
        let ready_ids: Vec<String> = guard
            .pending
            .iter()
            .filter_map(|(id, entry)| {
                if entry.workspace_id != workspace_id
                    || Self::is_hard_redline(&entry.kind, entry.target_path.as_deref())
                {
                    return None;
                }
                let granted = ws_trusted
                    || (!Self::is_never_auto_trusted(&entry.kind)
                        && Self::session_grant_key(&entry.workspace_id, &entry.kind)
                            .is_some_and(|k| guard.session_grants.contains(&k)));
                granted.then(|| id.clone())
            })
            .collect();

        for id in ready_ids {
            guard.pending_order.retain(|item| item != &id);
            if let Some(mut entry) = guard.pending.remove(&id) {
                let chunk_token = if matches!(entry.kind, ApprovalKind::BinaryWrite { .. }) {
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

    pub fn issue_binary_chunk_token(&self, workspace_id: &str, target: &Path) -> String {
        let tok = generate_mcp_token_192bit();
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .binary_chunks
            .insert((workspace_id.to_string(), normalize_key_path(target)), tok.clone());
        tok
    }

    pub fn verify_and_consume_binary_chunk(
        &self,
        workspace_id: &str,
        target: &Path,
        chunk_token: &str,
    ) -> bool {
        if Self::protected_binary_path(target) || self.kill_switched.load(Ordering::SeqCst) || chunk_token.is_empty() {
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
        guard.binary_chunks.clear();
        guard.one_time_passes.clear();
    }

    pub fn trigger_kill_switch(&self) {
        self.kill_switched.store(true, Ordering::SeqCst);
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.session_grants.clear();
        guard.trusted_workspaces.clear();
        guard.binary_chunks.clear();
        guard.one_time_passes.clear();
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

    pub fn deny_all_pending(&self) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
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
            ApprovalKind::Command(RiskLevel::Red) | ApprovalKind::ScriptWrite | ApprovalKind::PhoneSensitive(_)
        )
    }

    pub(crate) fn protected_binary_path(path: &Path) -> bool {
        use crate::security::path_guard::PathGuard;
        PathGuard::is_executable_script_or_hook(path)
            || path.ancestors().filter_map(Path::file_name).any(|part| PathGuard::is_lingo_config(Path::new(part)))
    }

    fn is_hard_redline(kind: &ApprovalKind, target_path: Option<&Path>) -> bool {
        Self::is_never_auto_trusted(kind) || (matches!(kind, ApprovalKind::BinaryWrite { .. })
            && target_path.is_some_and(Self::protected_binary_path))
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

        // 1. Protected binary targets (.git/hooks, .lingo, script) must NOT be auto-approved even when trusted
        for (idx, rel) in [".git/hooks/pre-commit", ".lingo/rules.json", "deploy.ps1"].iter().enumerate() {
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
}
