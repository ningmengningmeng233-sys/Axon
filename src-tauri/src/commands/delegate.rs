//! 异步 Gemini 任务队列与 Worktree 沙盒控制面桌面 IPC（v2.5.0）。

use super::spawn_blocking_ipc;
use crate::mcp::tools::{
    delegate_gemini::DelegateOverviewDto,
    worktree_sandbox::{WorktreeActionResultDto, WorktreeMergePreviewDto, WorktreeSandboxItemDto},
};
use crate::state::AppRuntimeState;
use crate::AppError;
use std::sync::Arc;
use tauri::State;

pub fn list_delegate_tasks(state: State<'_, Arc<AppRuntimeState>>) -> DelegateOverviewDto {
    state.mcp_service().delegate_manager().overview()
}

pub fn cancel_delegate_task(
    state: State<'_, Arc<AppRuntimeState>>,
    task_id: String,
) -> Result<DelegateOverviewDto, AppError> {
    state
        .mcp_service()
        .delegate_manager()
        .cancel_task(&task_id)
}

pub fn reset_delegate_circuit(state: State<'_, Arc<AppRuntimeState>>) -> DelegateOverviewDto {
    state.mcp_service().delegate_manager().reset_circuit()
}

pub async fn list_worktree_sandboxes(
    state: Arc<AppRuntimeState>,
) -> Result<Vec<WorktreeSandboxItemDto>, AppError> {
    spawn_blocking_ipc(move || {
        let ws = state.active_workspace();
        let root = ws.path_guard.canonical_root().to_path_buf();
        state
            .mcp_service()
            .worktree_sandboxes()
            .list_sandboxes(&root)
    })
    .await
}

pub async fn preview_worktree_merge(
    state: Arc<AppRuntimeState>,
    sandbox_id: String,
) -> Result<WorktreeMergePreviewDto, AppError> {
    spawn_blocking_ipc(move || {
        let ws = state.active_workspace();
        let root = ws.path_guard.canonical_root().to_path_buf();
        let ws_id = ws.workspace_id.clone();
        state.mcp_service().worktree_sandboxes().preview_merge(
            &ws_id,
            &root,
            Some(sandbox_id.as_str()),
            None,
        )
    })
    .await
}

pub async fn apply_worktree_merge(
    state: Arc<AppRuntimeState>,
    sandbox_id: String,
    confirmation_id: String,
) -> Result<WorktreeActionResultDto, AppError> {
    spawn_blocking_ipc(move || {
        if state.approval_gate().is_kill_switched() {
            return Err(AppError::Security(
                "已开启断开保护，已拦截 Worktree 沙盒合入操作".into(),
            ));
        }
        let ws = state.active_workspace();
        if ws.read_only {
            return Err(AppError::Security(
                "当前工作区处于只读模式，无法合入 Worktree 沙盒".into(),
            ));
        }
        let root = ws.path_guard.canonical_root().to_path_buf();
        let ws_id = ws.workspace_id.clone();
        state
            .mcp_service()
            .worktree_sandboxes()
            .apply_merge_verified(
                &ws_id,
                &root,
                Some(sandbox_id.as_str()),
                None,
                &confirmation_id,
            )
    })
    .await
}

pub async fn discard_worktree_sandbox(
    state: Arc<AppRuntimeState>,
    sandbox_id: String,
) -> Result<WorktreeActionResultDto, AppError> {
    spawn_blocking_ipc(move || {
        if state.approval_gate().is_kill_switched() {
            return Err(AppError::Security(
                "已开启断开保护，已拦截 Worktree 沙盒丢弃操作".into(),
            ));
        }
        let ws = state.active_workspace();
        if ws.read_only {
            return Err(AppError::Security(
                "当前工作区处于只读模式，无法移除 Worktree 沙盒".into(),
            ));
        }
        let root = ws.path_guard.canonical_root().to_path_buf();
        state
            .mcp_service()
            .worktree_sandboxes()
            .discard_sandbox(&root, Some(sandbox_id.as_str()), None)
    })
    .await
}
