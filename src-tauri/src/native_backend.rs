use crate::approval_flow::approval_payload_from_request;
use crate::events::{emit_ball_state, EVENT_APPROVAL_REQUEST, EVENT_MONITOR_UPDATED};
use crate::mcp::tools::workflow::{WorkflowAnswerRequest, WorkflowControlError};
use crate::monitor::{
    LimitProviderStatus, PlanPushOutcome, PlanPushRequest, PlanRevokeAckOutcome,
    PlanRevokeAckRequest, PushPlanError,
};
use crate::native_host::NativeControlBackend;
use crate::security::approval::{ApprovalGate, ApprovalRequest};
use crate::state::AppRuntimeState;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};

pub(crate) struct AxonNativeBackend {
    app: Option<AppHandle>,
    state: Arc<AppRuntimeState>,
}

impl AxonNativeBackend {
    pub(crate) fn new(app: Option<AppHandle>, state: Arc<AppRuntimeState>) -> Self {
        Self { app, state }
    }
}

impl NativeControlBackend for AxonNativeBackend {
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
        let ws_path = active_ws
            .path_guard
            .canonical_root()
            .to_string_lossy()
            .to_string();
        let tok_snap = self.state.token_stats.snapshot();
        let plan_revocations = self.state.monitor.list_pending_plan_revocations();
        let plan_store_warning = self.state.monitor.pushed_store_warning();
        serde_json::json!({
            "service": {
                "state": "ready",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "registry": "ready",
            "enforcement": "active",
            "connections": [
                {
                    "id": "axon-local",
                    "label": "智枢本机",
                }
            ],
            "projects": [
                {
                    "id": ws_id,
                    "name": ws_name,
                    "path": ws_path,
                    "tasks": [],
                    "isDefault": true,
                }
            ],
            "pendingCount": self.state.approval_gate.pending_count(),
            "killSwitched": self.state.approval_gate.is_kill_switched(),
            "capabilities": {
                "plan_sync_v2": true,
                "workflow_v1": true,
            },
            "plan_revocations": plan_revocations,
            "plan_store_warning": plan_store_warning,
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

    fn push_plan_quota(&self, mut status: LimitProviderStatus) -> Result<u64, String> {
        if status.updated_at_ms == 0 {
            status.updated_at_ms = crate::monitor::limits::now_unix_ms();
        }
        let updated_at_ms = status.updated_at_ms;
        let snap = self.state.monitor.upsert_pushed_plan_limit(status)?;
        if let Some(ref app) = self.app {
            let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
        }
        Ok(updated_at_ms)
    }

    fn push_plan_quota_v2(
        &self,
        mut req: PlanPushRequest,
    ) -> Result<PlanPushOutcome, PushPlanError> {
        if req.status.updated_at_ms == 0 {
            req.status.updated_at_ms = crate::monitor::limits::now_unix_ms();
        }
        let (outcome, snap) = self.state.monitor.push_plan_quota_with_meta(req)?;
        if let Some(ref app) = self.app {
            let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
        }
        Ok(outcome)
    }

    fn ack_plan_revocation(
        &self,
        req: PlanRevokeAckRequest,
    ) -> Result<PlanRevokeAckOutcome, String> {
        self.state.monitor.ack_plan_revocation(req)
    }

    fn workflow_get(&self) -> Result<serde_json::Value, WorkflowControlError> {
        Ok(self.state.mcp_service.workflow_get())
    }

    fn workflow_answer(
        &self,
        req: WorkflowAnswerRequest,
    ) -> Result<serde_json::Value, WorkflowControlError> {
        self.state.mcp_service.workflow_answer(req)
    }

    fn workflow_cancel(
        &self,
        choice_id: &str,
    ) -> Result<serde_json::Value, WorkflowControlError> {
        self.state.mcp_service.workflow_cancel(choice_id)
    }

    fn handle_private_native_op(
        &self,
        op: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        crate::ext::handle_private_native_op(&self.state, op, payload)
    }

    fn handle_private_native_op_async<'a>(
        &'a self,
        op: &'a str,
        payload: serde_json::Value,
    ) -> crate::native_host::PrivateNativeOpFuture<'a> {
        let state = Arc::clone(&self.state);
        let op_owned = op.to_string();
        Box::pin(dispatch_axon_private_native_op(state, op_owned, payload))
    }
}

pub(crate) async fn dispatch_axon_private_native_op(
    state: Arc<AppRuntimeState>,
    op: String,
    payload: serde_json::Value,
) -> Result<serde_json::Value, String> {
    #[cfg(feature = "private-ext")]
    {
        crate::ext::handle_private_native_op_async(state, op, payload).await
    }
    #[cfg(not(feature = "private-ext"))]
    {
        crate::ext::handle_private_native_op(&state, &op, payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn axon_native_backend_dashboard_data_reports_ready_service_and_active_enforcement() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let state = Arc::new(AppRuntimeState::new_for_test(&ws));
        let backend = AxonNativeBackend::new(None, state);

        let dash = crate::native_host::normalize_dashboard_data(backend.dashboard_data());
        assert_eq!(dash["service"]["state"], "ready");
        assert_eq!(dash["service"]["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(dash["enforcement"], "active");
        assert_eq!(dash["connections"].as_array().unwrap().len(), 1);
        assert_eq!(dash["connections"][0]["id"], "axon-local");
        assert_eq!(dash["projects"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn dispatch_axon_private_native_op_rejects_unknown_op_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let state = Arc::new(AppRuntimeState::new_for_test(&ws));

        let err = dispatch_axon_private_native_op(state, "unknown.op".to_string(), json!({}))
            .await
            .expect_err("unknown private op should fail");
        assert!(!err.is_empty());
    }

    #[tokio::test]
    async fn axon_native_backend_workflow_ops_enforce_b5_idempotency_and_forbid_approval_fields() {
        use crate::mcp::tools::workflow::AskUserChoiceArgs;
        use crate::native_host::dispatch_native_request_async;

        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let state = Arc::new(AppRuntimeState::new_for_test(&ws));
        let backend = AxonNativeBackend::new(None, Arc::clone(&state));

        // Create a pending choice via MCP WorkflowStore
        let ctx = state.mcp_service.active_workflow_context();
        let (card, _, _) = state
            .mcp_service
            .inner()
            .workflow
            .create_or_get_choice(
                "gemini",
                &ctx,
                &AskUserChoiceArgs {
                    action: None,
                    operation_id: Some("op-native-1".into()),
                    choice_id: None,
                    title: Some("代码风格偏好".into()),
                    question: Some("偏向紧凑还是详细注释？".into()),
                    options: Some(vec!["紧凑".into(), "详细注释".into()]),
                    multi_select: Some(false),
                    allow_custom: Some(false),
                    wait_secs: None,
                },
            )
            .unwrap();
        let cid = card["choiceId"].as_str().unwrap().to_string();

        // 1. workflow.get lists the pending choice
        let got = dispatch_native_request_async(&json!({"v": 1, "op": "workflow.get"}), &backend).await;
        assert_eq!(got["ok"], true);
        assert_eq!(got["data"]["choices"].as_array().unwrap().len(), 1);
        assert_eq!(got["data"]["choices"][0]["choiceId"], cid);

        // 2. Reject approval-bypass fields on workflow.answer
        let bypass = dispatch_native_request_async(
            &json!({
                "v": 1,
                "op": "workflow.answer",
                "choiceId": cid,
                "version": 1,
                "selectedValues": ["紧凑"],
                "decision": "allow_all"
            }),
            &backend,
        )
        .await;
        assert_eq!(bypass["ok"], false);
        assert_eq!(bypass["error"]["code"], "forbidden_field");

        // 3. Reject customText when allow_custom == false
        let bad_custom = dispatch_native_request_async(
            &json!({
                "v": 1,
                "op": "workflow.answer",
                "choiceId": cid,
                "version": 1,
                "selectedValues": ["紧凑"],
                "customText": "额外文本"
            }),
            &backend,
        )
        .await;
        assert_eq!(bad_custom["ok"], false);
        assert_eq!(bad_custom["error"]["code"], "custom_disallowed");

        // 4. Valid answer + double-click idempotent replay + conflict rejection
        let ok1 = dispatch_native_request_async(
            &json!({
                "v": 1,
                "op": "workflow.answer",
                "choiceId": cid,
                "version": 1,
                "selectedValues": ["紧凑"]
            }),
            &backend,
        )
        .await;
        assert_eq!(ok1["ok"], true);
        assert_eq!(ok1["data"]["status"], "answered");
        assert_eq!(ok1["data"]["idempotentReplay"], false);

        let ok_dup = dispatch_native_request_async(
            &json!({
                "v": 1,
                "op": "workflow.answer",
                "choiceId": cid,
                "version": 1,
                "selectedValues": ["紧凑"]
            }),
            &backend,
        )
        .await;
        assert_eq!(ok_dup["ok"], true);
        assert_eq!(ok_dup["data"]["idempotentReplay"], true);

        let conflict = dispatch_native_request_async(
            &json!({
                "v": 1,
                "op": "workflow.answer",
                "choiceId": cid,
                "version": 2,
                "selectedValues": ["详细注释"]
            }),
            &backend,
        )
        .await;
        assert_eq!(conflict["ok"], false);
        assert_eq!(conflict["error"]["code"], "answer_conflict");
    }
}
