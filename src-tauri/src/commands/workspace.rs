use super::{spawn_blocking_ipc, CmdStateExt};
use crate::approval_flow::approval_payload_from_request;
use crate::config::compute_workspace_id;
use crate::dto::{RollbackSessionResult, SwitchWorkspaceOutcome, WorkspaceRulesPayload};
use crate::events::{emit_ball_state, EVENT_APPROVAL_REQUEST, EVENT_WORKSPACE_CHANGED};
use crate::log_vault::ActivitySessionGroup;
use crate::state::{AppRuntimeState, ROOT_CHANGE_LOCK};
use crate::AppError;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

pub async fn switch_workspace(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    new_root: String,
    terminate_old_jobs: bool,
) -> Result<SwitchWorkspaceOutcome, AppError> {
    let outcome = crate::workspace::switch_workspace_async(
        Arc::clone(state.inner()),
        PathBuf::from(&new_root),
        terminate_old_jobs,
    )
    .await?;
    emit_ball_state(&app, state.inner(), "");
    if outcome.switched {
        let _ = app.emit(EVENT_WORKSPACE_CHANGED, &outcome.workspace_id);
    }
    Ok(outcome)
}

#[tauri::command]
pub fn toggle_workspace_readonly(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    read_only: bool,
) -> Result<bool, AppError> {
    let (ws_id, actual_ro, denied) = state.set_active_workspace_readonly(read_only)?;
    if actual_ro && denied > 0 && state.approval_gate.next_pending_request().is_none() {
        if let Some(win) = app.get_webview_window("approve") {
            let _ = win.destroy();
        }
    }
    let _ = app.emit(EVENT_WORKSPACE_CHANGED, &ws_id);
    emit_ball_state(&app, state.inner(), "");
    Ok(actual_ro)
}

#[tauri::command]
pub fn set_workspace_trust(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    trusted: bool,
) -> Result<bool, AppError> {
    let ws_id = state.active_workspace_id();
    if trusted {
        state.approval_gate.trust_workspace(&ws_id);
        if let Some(next_req) = state.approval_gate.next_pending_request() {
            let _ = app.emit(EVENT_APPROVAL_REQUEST, approval_payload_from_request(&next_req));
        } else if let Some(win) = app.get_webview_window("approve") {
            let _ = win.destroy();
        }
    } else {
        state.approval_gate.revoke_workspace_trust(&ws_id);
    }
    let now_trusted = state.approval_gate.is_workspace_trusted(&ws_id);
    state.update_config(|cfg| {
        let mut pol = cfg.policy_for_workspace(&ws_id);
        pol.trusted_auto_approve = now_trusted;
        if !trusted {
            pol.full_auto = false;
        }
        cfg.set_workspace_policy(&ws_id, pol);
    })?;
    let _ = app.emit(EVENT_WORKSPACE_CHANGED, ws_id);
    emit_ball_state(&app, state.inner(), "");
    Ok(now_trusted)
}

#[tauri::command]
pub fn set_workspace_full_auto(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    enabled: bool,
    workspace_id: Option<String>,
) -> Result<bool, String> {
    let (ws_id, now_full_auto) = state
        .apply_workspace_full_auto(workspace_id.as_deref(), enabled)?;
    if enabled {
        if let Some(next_req) = state.approval_gate.next_pending_request() {
            let _ = app.emit(EVENT_APPROVAL_REQUEST, approval_payload_from_request(&next_req));
        } else if let Some(win) = app.get_webview_window("approve") {
            let _ = win.destroy();
        }
    }
    let _ = app.emit(EVENT_WORKSPACE_CHANGED, &ws_id);
    emit_ball_state(&app, state.inner(), "");
    Ok(now_full_auto)
}

pub async fn undo_checkpoint(
    state: Arc<AppRuntimeState>,
    checkpoint_id: Option<String>,
    recent_minutes: Option<u64>,
) -> Result<Vec<String>, AppError> {
    spawn_blocking_ipc(move || {
        let _change = ROOT_CHANGE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ws = state.active_workspace();
        if ws.read_only {
            return Err(AppError::Security("只读模式下无法恢复快照".into()));
        }
        let guard = Arc::clone(&ws.path_guard);
        let store = state.checkpoints.scoped(Arc::clone(&guard));
        let mins = recent_minutes.unwrap_or(5).clamp(1, 1440);
        let mut restored_count = 0;
        for g in guard.roots().filter(|g| !g.read_only) {
            let ws_id = compute_workspace_id(g.canonical_root());
            if let Some(id) = &checkpoint_id {
                if store.contains_id(&ws_id, id) {
                    let restored = store.undo_single(&ws_id, id)?;
                    return Ok(vec![restored.display().to_string()]);
                }
            } else {
                restored_count += store.undo_recent_minutes(&ws_id, mins)?;
            }
        }
        if checkpoint_id.is_some() {
            return Err(AppError::Security("快照不在可写工作区".into()));
        }
        Ok((0..restored_count)
            .map(|i| format!("restored_item_{}", i + 1))
            .collect())
    })
    .await
}

pub async fn add_workspace_folder(
    app: AppHandle, state: Arc<AppRuntimeState>,
) -> Result<bool, AppError> {
    use tauri_plugin_dialog::DialogExt;
    let dialog = app.clone();
    let picked = tokio::task::spawn_blocking(move || {
        dialog.dialog().file().set_title("添加授权目录").blocking_pick_folder()
    }).await.map_err(|e| AppError::Platform(e.to_string()))?;
    let Some(path) = picked else { return Ok(false); };
    let path = path.into_path().map_err(|e| AppError::Platform(e.to_string()))?;
    state.change_extra(path, true)?;
    let _ = app.emit(EVENT_WORKSPACE_CHANGED, state.active_workspace_id());
    Ok(true)
}

#[tauri::command]
pub fn remove_workspace_folder(
    app: AppHandle, state: State<'_, Arc<AppRuntimeState>>, path: PathBuf,
) -> Result<(), AppError> {
    state.change_extra(path, false)?;
    let _ = app.emit(EVENT_WORKSPACE_CHANGED, state.active_workspace_id());
    Ok(())
}

pub async fn workspace_checks(state: Arc<AppRuntimeState>) -> Result<Vec<serde_json::Value>, AppError> {
    let guard = state.path_guard();
    tokio::task::spawn_blocking(move || guard.roots().map(|g| serde_json::json!({
        "path": g.canonical_root(), "read_only": g.read_only, "checks": g.project_checks()
    })).collect::<Vec<_>>()).await.map_err(|e| AppError::Platform(e.to_string()))
}

pub async fn pick_workspace_folder(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
) -> Result<Option<SwitchWorkspaceOutcome>, AppError> {
    use tauri_plugin_dialog::DialogExt;
    let current_dir = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .active_workspace
        .clone();
    let app_for_dialog = app.clone();
    let picked = tokio::task::spawn_blocking(move || {
        let mut builder = app_for_dialog.dialog().file().set_title("选择智枢工作文件夹");
        if let Some(dir) = current_dir.filter(|p| p.is_dir()) {
            builder = builder.set_directory(dir);
        }
        builder.blocking_pick_folder()
    })
    .await
    .map_err(|e| AppError::Platform(e.to_string()))?;

    let Some(file_path) = picked else {
        return Ok(None);
    };
    let path_buf = file_path
        .into_path()
        .map_err(|e| AppError::Platform(e.to_string()))?;
    let outcome =
        crate::workspace::switch_workspace_async(Arc::clone(state.inner()), path_buf, false).await?;
    emit_ball_state(&app, state.inner(), "");
    if outcome.switched {
        let _ = app.emit(EVENT_WORKSPACE_CHANGED, &outcome.workspace_id);
    }
    Ok(Some(outcome))
}

#[tauri::command]
pub fn open_path_in_explorer(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    target: String,
) -> Result<(), AppError> {
    use tauri_plugin_opener::OpenerExt;
    let path: PathBuf = match target.as_str() {
        "logs" => state
            .paths
            .as_ref()
            .map(|p| p.logs_dir.join("lingohub.log"))
            .filter(|p| p.exists())
            .or_else(|| state.paths.as_ref().map(|p| p.logs_dir.clone()))
            .ok_or_else(|| AppError::Io("日志目录不可用".into()))?,
        _ => state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .active_workspace
            .clone()
            .ok_or_else(|| AppError::Io("尚未选择工作文件夹".into()))?,
    };
    app.opener()
        .open_path(path.to_string_lossy().to_string(), None::<&str>)
        .map_err(|e| AppError::Platform(e.to_string()))
}

#[tauri::command]
pub fn get_workspace_rules(
    state: State<'_, Arc<AppRuntimeState>>,
) -> Result<WorkspaceRulesPayload, AppError> {
    state.get_workspace_rules()
}

#[tauri::command(rename_all = "snake_case")]
pub fn save_workspace_rules(
    state: State<'_, Arc<AppRuntimeState>>,
    ignore_text: String,
    rules_text: String,
) -> Result<WorkspaceRulesPayload, AppError> {
    state.save_workspace_rules(&ignore_text, &rules_text)
}

pub async fn get_activity_sessions(
    state: Arc<AppRuntimeState>,
    limit: Option<usize>,
) -> Result<Vec<ActivitySessionGroup>, String> {
    let st = Arc::clone(state.inner());
    let cap = limit.unwrap_or(50).clamp(1, 200);
    tokio::task::spawn_blocking(move || {
        let ws_id = st.active_workspace_id();
        st.log_vault.list_activity_sessions(&ws_id, cap)
    })
    .await
    .map_err(|e| format!("读取会话记录异常: {}", e))
}

pub async fn rollback_session(
    state: Arc<AppRuntimeState>,
    checkpoint_ids: Vec<String>,
) -> Result<RollbackSessionResult, AppError> {
    spawn_blocking_ipc(move || {
        let _change = ROOT_CHANGE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ws = state.active_workspace();
        let guard = Arc::clone(&ws.path_guard);
        let store = state.checkpoints.scoped(Arc::clone(&guard));
        let (mut restored, mut errors) = (0, Vec::new());
        let mut pending = checkpoint_ids;
        if !ws.read_only {
            for g in guard.roots().filter(|g| !g.read_only) {
                let ws_id = compute_workspace_id(g.canonical_root());
                let (found, rest): (Vec<_>, Vec<_>) =
                    pending.into_iter().partition(|id| store.contains_id(&ws_id, id));
                pending = rest;
                let (n, errs) = store.undo_batch(&ws_id, &found);
                restored += n;
                errors.extend(errs);
            }
        }
        if !pending.is_empty() {
            errors.push("部分快照不在可写工作区".to_string());
        }
        Ok(RollbackSessionResult { restored, errors })
    })
    .await
}

#[tauri::command]
pub fn list_recent_checkpoints(
    state: State<'_, Arc<AppRuntimeState>>,
    limit: Option<usize>,
) -> Vec<crate::security::checkpoint::CheckpointSummary> {
    let cap = limit.unwrap_or(20).clamp(1, 50);
    let mut entries = state.path_guard().roots().flat_map(|g| state.checkpoints
        .list_recent_entries(&compute_workspace_id(g.canonical_root()), cap)).collect::<Vec<_>>();
    entries.sort_by_key(|e| std::cmp::Reverse(e.ts_unix_secs));
    entries.truncate(cap);
    entries
}
