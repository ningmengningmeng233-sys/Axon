use super::CmdStateExt;
use crate::approval_flow::{
    approval_payload_from_request, focus_or_open_approval, release_kill_switch_and_sync,
    resolve_approval_core, trigger_kill_switch_ui,
};
use crate::dto::ApprovalRequestEventPayload;
use crate::events::{emit_ball_done, emit_ball_state, EVENT_APPROVAL_REQUEST, EVENT_WORKSPACE_CHANGED};
use crate::state::AppRuntimeState;
use crate::AppError;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

pub async fn trigger_kill_switch(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
) -> Result<(), AppError> {
    state
        .log_vault
        .emit_log("WARN", "kill_switch", "Kill Switch triggered by user");
    trigger_kill_switch_ui(&app, state.inner());
    Ok(())
}

#[tauri::command]
pub fn release_kill_switch(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
) {
    release_kill_switch_and_sync(state.inner());
    state
        .log_vault
        .emit_log("INFO", "kill_switch", "Kill Switch released");
    emit_ball_state(&app, state.inner(), "");
    emit_ball_done(&app, "已恢复", 1500);
}

#[tauri::command]
pub fn get_pending_approval(
    state: State<'_, Arc<AppRuntimeState>>,
) -> Option<ApprovalRequestEventPayload> {
    state
        .approval_gate
        .next_pending_request()
        .map(|r| approval_payload_from_request(&r))
}

#[tauri::command]
pub fn resolve_approval(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    id: String,
    approved: bool,
    remember_session: bool,
    edited_command: Option<String>,
    trust_workspace: Option<bool>,
    allow_similar_prefix: Option<String>,
    grant_mode: Option<String>,
) -> Result<bool, String> {
    let outcome = match resolve_approval_core(
        state.inner(),
        &id,
        approved,
        remember_session,
        edited_command,
        trust_workspace,
        allow_similar_prefix,
        grant_mode,
    ) {
        Ok(out) => out,
        Err(err) => {
            if let Some(next_req) = state.approval_gate.next_pending_request() {
                let payload = approval_payload_from_request(&next_req);
                let _ = app.emit(EVENT_APPROVAL_REQUEST, payload);
            } else {
                if let Some(win) = app.get_webview_window("approve") {
                    let _ = win.destroy();
                }
                crate::platform::trim_working_set();
                emit_ball_done(&app, "已拒绝（命令校验未通过）", 2200);
            }
            emit_ball_state(&app, state.inner(), "");
            return Err(err);
        }
    };
    if outcome.full_auto_early_false {
        return Ok(false);
    }
    if outcome.policy_dirty {
        let _ = app.emit(EVENT_WORKSPACE_CHANGED, &outcome.target_ws_id);
    }
    if let Some(next_req) = state.approval_gate.next_pending_request() {
        let payload = approval_payload_from_request(&next_req);
        let _ = app.emit(EVENT_APPROVAL_REQUEST, payload);
        // Keep the same webview and keyboard focus as the queue advances.
    } else {
        if let Some(win) = app.get_webview_window("approve") {
            let _ = win.destroy();
        }
        crate::platform::trim_working_set();
        let done_label = if !approved {
            "已拒绝"
        } else if outcome.was_edited {
            "已修改并放行"
        } else if outcome.now_full_auto {
            "已开启全自动放行"
        } else if outcome.trust_ws {
            "已信任本文件夹"
        } else if outcome.eff_prefix.is_some() {
            "已记住同类放行"
        } else {
            "已放行"
        };
        emit_ball_done(&app, done_label, 1800);
    }
    emit_ball_state(&app, state.inner(), "");
    Ok(outcome.resolved)
}

#[tauri::command]
pub fn revoke_command_prefix(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    workspace_id: String,
    prefix: String,
) -> Result<bool, AppError> {
    let removed = state
        .approval_gate
        .revoke_command_prefix(&workspace_id, &prefix);
    let latest = state
        .approval_gate
        .list_allowed_command_prefixes(&workspace_id);
    let changed = state.try_update_config_if(|cfg| {
        let mut pol = cfg.policy_for_workspace(&workspace_id);
        let dirty = pol.allowed_command_prefixes != latest;
        if dirty {
            pol.allowed_command_prefixes = latest;
            cfg.set_workspace_policy(&workspace_id, pol);
        }
        Ok((dirty || removed, dirty))
    })?;
    if changed || removed {
        let _ = app.emit(EVENT_WORKSPACE_CHANGED, &workspace_id);
    }
    Ok(removed)
}

#[tauri::command]
pub fn focus_approval_window(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
) -> bool {
    focus_or_open_approval(&app, state.inner())
}
