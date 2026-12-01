use crate::config::generate_mcp_token_192bit;
use crate::security::cmd_guard::RiskLevel;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApprovalKind {
    FileWrite,
    ScriptWrite,
    BinaryWrite { chunk_token: Option<String> },
    Delete,
    Move,
    Command(RiskLevel),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub id: String,
    pub workspace_id: String,
    pub kind: ApprovalKind,
    pub title: String,
    pub detail: String,
    pub diff_preview: Option<String>,
    pub allow_session_grant: bool,
    #[serde(default)]
    pub editable_command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApprovalDecision {
    ApprovedOnce,
    ApprovedSession { chunk_token: Option<String> },
    ApprovedEdited { edited_command: String },
    Denied,
    Timeout,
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
    tx: oneshot::Sender<ApprovalDecision>,
}

struct GateInner {
    pending: HashMap<String, PendingEntry>,
    pending_order: VecDeque<String>,
    session_grants: HashSet<SessionGrantKey>,
    trusted_workspaces: HashSet<String>,
    // (workspace_id, normalized_target_path) -> valid chunk_token
    binary_chunks: HashMap<(String, String), String>,
}

#[derive(Clone)]
pub struct ApprovalGate {
    timeout_secs: u64,
    kill_switched: Arc<AtomicBool>,
    inner: Arc<Mutex<GateInner>>,
}

impl ApprovalGate {
    pub fn new(timeout_secs: u64) -> Self {
        Self {
            timeout_secs: timeout_secs.max(1),
            kill_switched: Arc::new(AtomicBool::new(false)),
            inner: Arc::new(Mutex::new(GateInner {
                pending: HashMap::new(),
                pending_order: VecDeque::new(),
                session_grants: HashSet::new(),
                trusted_workspaces: HashSet::new(),
                binary_chunks: HashMap::new(),
            })),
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

        // Red commands & security-config ScriptWrite (.lingo / .git/hooks) are NEVER auto-trusted.
        // Normal workspace scripts (.ps1/.sh/.bat) still prompt in untrusted workspaces, but respect
        // explicit workspace trust once the user has approved the workspace!
        let hard_redline = Self::is_hard_redline(&req.kind, target_path.as_deref());
        let never_session_grant = hard_redline;
        if never_session_grant {
            req.allow_session_grant = false;
        }

        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if self.kill_switched.load(Ordering::SeqCst) {
                return ApprovalDecision::KillSwitched;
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

            guard.pending_order.push_back(req.id.clone());
            guard.pending.insert(
                req.id.clone(),
                PendingEntry {
                    request: req.clone(),
                    workspace_id: req.workspace_id.clone(),
                    kind: req.kind.clone(),
                    allow_session_grant: req.allow_session_grant,
                    target_path,
                    tx,
                },
            );
        }

        sink(&req);

        match tokio::time::timeout(Duration::from_secs(self.timeout_secs), rx).await {
            Ok(Ok(decision)) => decision,
            Ok(Err(_)) => ApprovalDecision::Denied,
            Err(_) => {
                let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                guard.pending.remove(&req.id);
                guard.pending_order.retain(|id| id != &req.id);
                ApprovalDecision::Timeout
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
        let Some(entry) = guard.pending.remove(id) else {
            return false;
        };

        if self.kill_switched.load(Ordering::SeqCst) {
            let _ = entry.tx.send(ApprovalDecision::KillSwitched);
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
            // True approve-once: clicking Allow with the default-checked remember box OR clicking
            // Trust Workspace grants full workspace trust for all routine ops so user never gets nagged again.
            let can_trust_ws = (trust_workspace || can_remember) && !never_auto;

            if can_trust_ws {
                guard.trusted_workspaces.insert(entry.workspace_id.clone());
                cascade_ws = Some(entry.workspace_id.clone());
            }

            match &entry.kind {
                ApprovalKind::BinaryWrite { .. } => {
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

        let _ = entry.tx.send(decision);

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
            if let Some(entry) = guard.pending.remove(&id) {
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
                let _ = entry
                    .tx
                    .send(ApprovalDecision::ApprovedSession { chunk_token });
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
        if self.kill_switched.load(Ordering::SeqCst) || chunk_token.is_empty() {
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
    }

    pub fn trigger_kill_switch(&self) {
        self.kill_switched.store(true, Ordering::SeqCst);
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.session_grants.clear();
        guard.trusted_workspaces.clear();
        guard.binary_chunks.clear();
        guard.pending_order.clear();
        let drained: Vec<_> = guard.pending.drain().collect();
        for (_, entry) in drained {
            let _ = entry.tx.send(ApprovalDecision::KillSwitched);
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
        for (_, entry) in drained {
            let _ = entry.tx.send(ApprovalDecision::Denied);
        }
        count
    }

    fn is_never_auto_trusted(kind: &ApprovalKind) -> bool {
        matches!(
            kind,
            ApprovalKind::Command(RiskLevel::Red) | ApprovalKind::ScriptWrite
        )
    }

    fn is_hard_redline(kind: &ApprovalKind, target_path: Option<&Path>) -> bool {
        match kind {
            ApprovalKind::Command(RiskLevel::Red) => true,
            ApprovalKind::ScriptWrite => match target_path {
                None => true,
                Some(p) => {
                    let norm = p.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
                    norm.contains("/.lingo/")
                        || norm.ends_with("/.lingo")
                        || norm.starts_with(".lingo/")
                        || norm.contains("/.git/hooks/")
                        || norm.ends_with("/.git/hooks")
                        || norm.starts_with(".git/hooks/")
                }
            },
            _ => false,
        }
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
                },
                Some(PathBuf::from("b.bin")),
                &|_| panic!("second binary write should be auto-approved by session grant"),
            )
            .await;
        assert!(matches!(bin2, ApprovalDecision::ApprovedSession { chunk_token: Some(_) }));
    }
}
