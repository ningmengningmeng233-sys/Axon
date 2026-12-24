use crate::approval_flow::approval_payload_from_request;
use crate::events::{emit_ball_state, EVENT_APPROVAL_REQUEST};
use crate::native_host::NativeControlBackend;
use crate::security::approval::{ApprovalGate, ApprovalRequest};
use crate::state::AppRuntimeState;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};

pub(crate) struct LingoNativeBackend {
    app: Option<AppHandle>,
    state: Arc<AppRuntimeState>,
}

impl LingoNativeBackend {
    pub(crate) fn new(app: Option<AppHandle>, state: Arc<AppRuntimeState>) -> Self {
        Self { app, state }
    }
}

impl NativeControlBackend for LingoNativeBackend {
    fn dashboard_data(&self) -> serde_json::Value {
        let notes: Vec<serde_json::Value> = self
            .state
            .owner_notes
            .list_recent(20)
            .iter()
            .map(crate::native_host::owner_note_item_to_json)
            .collect();
        let tunnel = self.state.tunnel_manager.state();
        let active_ws = self.state.active_workspace();
        let ws_id = active_ws.workspace_id.clone();
        let ws_ro = active_ws.read_only;
        let ws_name = active_ws
            .path_guard
            .canonical_root()
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace")
            .to_string();
        let tok_snap = self.state.token_stats.snapshot();
        serde_json::json!({
            "pendingCount": self.state.approval_gate.pending_count(),
            "killSwitched": self.state.approval_gate.is_kill_switched(),
            "workspace": {
                "id": ws_id,
                "name": ws_name,
                "readOnly": ws_ro,
            },
            "tunnel": {
                "phase": tunnel.phase_name(),
                "publicUrl": tunnel.public_url(),
            },
            "todayTokens": tok_snap.today.total_tokens,
            "ownerNotes": notes,
        })
    }

    fn list_pending_approvals(&self) -> Vec<ApprovalRequest> {
        self.state.approval_gate.list_pending_requests()
    }

    fn is_hard_redline_request(&self, req: &ApprovalRequest) -> bool {
        ApprovalGate::is_hard_redline_request(req)
    }

    fn resolve_approval_decision(&self, id: &str, approved: bool) -> bool {
        let ok = self
            .state
            .approval_gate
            .resolve_with_prefix(id, approved, false, false, None, None);
        if ok {
            if let Some(ref app) = self.app {
                if let Some(next_req) = self.state.approval_gate.next_pending_request() {
                    let payload = approval_payload_from_request(&next_req);
                    let _ = app.emit(EVENT_APPROVAL_REQUEST, payload);
                } else if let Some(win) = app.get_webview_window("approve") {
                    let _ = win.destroy();
                }
                emit_ball_state(app, &self.state, "");
            }
        }
        ok
    }

    fn stop_call(&self, id: &str) -> Result<bool, String> {
        let ws_id = self.state.active_workspace_id();
        self.state
            .jobs
            .kill_job(&ws_id, id)
            .map_err(|e| e.to_string())
    }

    fn enqueue_note(
        &self,
        client_tag: Option<&str>,
        text: String,
        mode: &str,
        from: &str,
    ) -> serde_json::Value {
        let item = self.state.owner_notes.enqueue(client_tag, text, mode, from);
        crate::native_host::owner_note_item_to_json(&item)
    }

    fn cancel_note(&self, id: &str) -> bool {
        self.state.owner_notes.cancel(id)
    }

    #[cfg(feature = "private-ext")]
    fn sync_webquota_session(
        &self,
        payload: crate::webquota::session::WebQuotaSessionPayload,
    ) -> Result<serde_json::Value, String> {
        let payload = if self.state.env_shield.is_enabled() {
            let observed_tier: crate::env_shield::slots::ShieldTierGroup = self
                .state
                .webquota
                .observed_tier_for_label(&payload.label)
                .into();
            self.state
                .env_shield
                .verify_gemini_web_session_sync(payload, observed_tier)?
        } else {
            crate::webquota::session::sanitize_session_payload(payload)?
        };

        let disabled = self
            .state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .webquota
            .disabled_accounts
            .clone();
        let admin_token = self
            .state
            .secrets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .webquota_admin_token
            .clone()
            .unwrap_or_default();
        let webquota = Arc::clone(&self.state.webquota);
        let handle = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("创建同步运行时失败: {}", e))?;
            rt.block_on(webquota.sync_session(payload, &disabled, &admin_token))
        });
        handle
            .join()
            .map_err(|_| "网页额度会话同步线程异常退出".to_string())?
    }
}
