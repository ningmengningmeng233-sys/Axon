use crate::dto::ApprovalRequestEventPayload;
use crate::events::{emit_ball_state, EVENT_APPROVAL_REQUEST};
use crate::security::approval::{ApprovalGate, ApprovalKind, ApprovalRequest, VerifiedApprovalFacts};
use crate::security::cmd_guard::RiskLevel;
use crate::state::AppRuntimeState;
use crate::windows::show_or_create_window_bg;
use crate::workspace::sync_extra_workspaces_full_auto;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

pub fn approval_payload_from_request(req: &ApprovalRequest) -> ApprovalRequestEventPayload {
    let risk = match req.kind {
        ApprovalKind::Command(lvl) => lvl,
        ApprovalKind::OAuthPairing
        | ApprovalKind::WindowScreenshot
        | ApprovalKind::PhoneSensitive(_) => RiskLevel::Red,
        ApprovalKind::ScriptWrite => {
            if req.allow_session_grant {
                RiskLevel::Yellow
            } else {
                RiskLevel::Red
            }
        }
        _ => RiskLevel::Yellow,
    };
    let verified_facts = if !req.verified_facts.action_label.trim().is_empty() {
        req.verified_facts.clone()
    } else {
        VerifiedApprovalFacts {
            action_label: req.title.clone(),
            files_preview: Vec::new(),
            total_files: 0,
            risk_level: risk,
            risk_reason: if req.detail.trim().is_empty() {
                "需要你确认后才会放行".to_string()
            } else {
                req.detail.clone()
            },
            raw_command: req.verified_facts.raw_command.clone(),
            raw_diff: req
                .verified_facts
                .raw_diff
                .clone()
                .or_else(|| req.diff_preview.clone()),
        }
    };
    let allow_similar_prefix = if matches!(req.kind, ApprovalKind::Command(RiskLevel::Yellow))
        && !ApprovalGate::is_hard_redline_request(req)
    {
        crate::security::approval::extract_safe_command_prefix_from_facts(&verified_facts)
    } else {
        None
    };
    ApprovalRequestEventPayload {
        id: req.id.clone(),
        workspace_id: req.workspace_id.clone(),
        kind: req.kind.clone(),
        risk_level: risk,
        title: req.title.clone(),
        detail: req.detail.clone(),
        diff_preview: req.diff_preview.clone(),
        allow_session_grant: req.allow_session_grant,
        timeout_secs: 0,
        editable_command: req.editable_command.clone(),
        ai_reason: req.ai_reason.clone(),
        verified_facts,
        allow_similar_prefix,
    }
}

pub fn handle_approve_window_close_requested(state: &AppRuntimeState) -> usize {
    state.approval_gate.deny_all_and_clear_passes_if_pending()
}

pub(crate) fn release_kill_switch_and_sync(state: &AppRuntimeState) {
    state.approval_gate.release_kill_switch();
    let policies = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .workspace_policies
        .clone();
    state.approval_gate.sync_workspace_policies(&policies);
}

pub(crate) fn trigger_kill_switch_ui(app: &AppHandle, state: &AppRuntimeState) {
    state.approval_gate.trigger_kill_switch();
    *state
        .last_mcp_connected
        .write()
        .unwrap_or_else(|p| p.into_inner()) = None;
    let _ = state.jobs.kill_all_jobs();
    if let Some(win) = app.get_webview_window("approve") {
        let _ = win.destroy();
    }
    emit_ball_state(app, state, "已断开");
}

pub(crate) fn focus_or_open_approval(app: &AppHandle, state: &AppRuntimeState) -> bool {
    let Some(next_req) = state.approval_gate.next_pending_request() else {
        emit_ball_state(app, state, "");
        return false;
    };
    let payload = approval_payload_from_request(&next_req);
    if let Some(win) = app.get_webview_window("approve") {
        let ui_zoom = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .appearance
            .ui_zoom
            .clamp(75, 150) as u8;
        crate::platform::apply_ui_zoom(&win, ui_zoom);
        let _ = win.unminimize();
        let _ = win.set_always_on_top(true);
        let _ = win.show();
        crate::platform::clamp_window_inside_work_area(&win);
        let _ = win.set_focus();
        let _ = app.emit(EVENT_APPROVAL_REQUEST, payload);
        true
    } else {
        show_or_create_window_bg(
            app.clone(),
            "approve",
            false,
            Some(Box::new(move |app_ready| {
                let app_d = app_ready.clone();
                let p_d = payload.clone();
                let _ = app_ready.emit(EVENT_APPROVAL_REQUEST, payload);
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(260)).await;
                    let _ = app_d.emit(EVENT_APPROVAL_REQUEST, p_d);
                });
            })),
        );
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolveApprovalOutcome {
    pub resolved: bool,
    pub was_edited: bool,
    pub now_full_auto: bool,
    pub trust_ws: bool,
    pub eff_prefix: Option<String>,
    pub target_ws_id: String,
    pub policy_dirty: bool,
    pub full_auto_early_false: bool,
}

pub(crate) fn resolve_approval_core(
    state: &AppRuntimeState,
    id: &str,
    approved: bool,
    remember_session: bool,
    edited_command: Option<String>,
    trust_workspace: Option<bool>,
    allow_similar_prefix: Option<String>,
    grant_mode: Option<String>,
) -> Result<ResolveApprovalOutcome, String> {
    let mode = grant_mode.as_deref().map(str::trim).unwrap_or("");
    let trust_ws = approved
        && (trust_workspace.unwrap_or(false) || mode == "allow_all" || mode == "trust_workspace");

    // 批准时若带有编辑后的命令，必须先按执行字段长度上限与 Unicode 16.0.0 Cc/Cf/Zl/Zp 复核；
    // 校验失败时立即将待决请求置为拒绝状态并唤醒等待方，严禁静默截断、剥离字符或回退执行原命令。
    if approved {
        if let Some(ref raw_edit) = edited_command {
            if !raw_edit.is_empty() && raw_edit.trim().is_empty() {
                state.approval_gate.reject_pending_by_id(id);
                return Err("编辑后的命令不能仅包含空白字符，已拒绝本次放行".to_string());
            }
            if let Err(err) =
                crate::security::cmd_guard::CmdGuard::validate_command_and_encoded(raw_edit)
            {
                state.approval_gate.reject_pending_by_id(id);
                return Err(err.to_string());
            }
        }
    }

    let was_edited = approved
        && edited_command
            .as_deref()
            .map(|s| !s.is_empty())
            .unwrap_or(false);
    let full_auto_req = approved && mode == "full_auto" && !was_edited;
    let has_similar_req = allow_similar_prefix
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let eff_prefix = if approved && !was_edited {
        match mode {
            "allow_once" | "deny" | "cancel" => None,
            "allow_similar" | "" => allow_similar_prefix
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            _ => None,
        }
    } else {
        None
    };
    let eff_remember = approved
        && !was_edited
        && mode != "allow_similar"
        && !has_similar_req
        && (remember_session || mode == "allow_session");
    let target_ws_id = state
        .approval_gate
        .list_pending_requests()
        .into_iter()
        .find(|r| r.id == id)
        .map(|r| r.workspace_id)
        .unwrap_or_else(|| state.active_workspace_id());

    let ok = if full_auto_req {
        let is_ro = {
            let active_ws_snap = state.active_workspace();
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            cfg.policy_for_workspace(&target_ws_id).read_only
                || (target_ws_id == active_ws_snap.workspace_id && active_ws_snap.read_only)
        };
        if is_ro || !state.approval_gate.resolve_with_full_auto(id, true) {
            return Ok(ResolveApprovalOutcome {
                resolved: false,
                was_edited,
                now_full_auto: false,
                trust_ws,
                eff_prefix,
                target_ws_id,
                policy_dirty: false,
                full_auto_early_false: true,
            });
        }
        true
    } else {
        state
            .approval_gate
            .resolve_with_prefix_checked(
                id,
                approved,
                eff_remember,
                trust_ws,
                eff_prefix.clone(),
                edited_command,
            )
            .map_err(|e| e.to_string())?
    };

    let now_full_auto = approved
        && !was_edited
        && full_auto_req
        && state.approval_gate.is_workspace_full_auto(&target_ws_id);
    let now_trusted =
        approved && !was_edited && state.approval_gate.is_workspace_trusted(&target_ws_id);
    let latest_prefixes = state
        .approval_gate
        .list_allowed_command_prefixes(&target_ws_id);
    let active_ws_snap = state.active_workspace();
    let active_ws = active_ws_snap.workspace_id.clone();
    let active_ro = active_ws_snap.read_only;
    let (policy_dirty, linked_full_auto_ws_ids) = state
        .try_update_config_if(|cfg| {
            let mut policy_dirty = false;
            let mut linked_full_auto_ws_ids = Vec::new();
            let mut pol = cfg.policy_for_workspace(&target_ws_id);
            if now_full_auto {
                if !pol.full_auto {
                    pol.full_auto = true;
                    policy_dirty = true;
                }
                if !pol.trusted_auto_approve {
                    pol.trusted_auto_approve = true;
                    policy_dirty = true;
                }
            }
            if now_trusted && !pol.trusted_auto_approve {
                pol.trusted_auto_approve = true;
                policy_dirty = true;
            }
            if pol.allowed_command_prefixes != latest_prefixes {
                pol.allowed_command_prefixes = latest_prefixes;
                policy_dirty = true;
            }
            if policy_dirty {
                cfg.set_workspace_policy(&target_ws_id, pol);
            }
            if now_full_auto {
                if active_ws != target_ws_id {
                    let mut active_pol = cfg.policy_for_workspace(&active_ws);
                    if !active_ro && !active_pol.read_only {
                        if !active_pol.full_auto || !active_pol.trusted_auto_approve {
                            active_pol.full_auto = true;
                            active_pol.trusted_auto_approve = true;
                            cfg.set_workspace_policy(&active_ws, active_pol);
                            policy_dirty = true;
                        }
                        linked_full_auto_ws_ids.push(active_ws.clone());
                    }
                }
                let (extra_ids, extra_changed) =
                    sync_extra_workspaces_full_auto(cfg, &active_ws, &target_ws_id, true);
                if extra_changed {
                    policy_dirty = true;
                }
                linked_full_auto_ws_ids.extend(extra_ids);
                if target_ws_id != active_ws {
                    let active_after = cfg.policy_for_workspace(&active_ws);
                    cfg.auto_approve_readonly_cmds = active_after.auto_approve_readonly_cmds;
                    cfg.auto_approve_normal_writes = active_after.auto_approve_normal_writes;
                }
            }
            Ok((policy_dirty, (policy_dirty, linked_full_auto_ws_ids)))
        })
        .map_err(|e| e.to_string())?;
    for ws_id in linked_full_auto_ws_ids {
        state.approval_gate.set_workspace_full_auto(&ws_id, true);
    }

    Ok(ResolveApprovalOutcome {
        resolved: ok,
        was_edited,
        now_full_auto,
        trust_ws,
        eff_prefix,
        target_ws_id,
        policy_dirty,
        full_auto_early_false: false,
    })
}
