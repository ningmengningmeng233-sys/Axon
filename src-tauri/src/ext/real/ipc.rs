//! 私有扩展 IPC 命令分发（复用 `crate::ipc` 的 `AllowWin` 权限校验与同步/异步宏）。

use super::{cmd_env_shield, cmd_webquota};
use crate::ipc::{async_arm, sync_arm, AllowWin};

pub(crate) fn dispatch_ipc(invoke: tauri::ipc::Invoke<tauri::Wry>) -> bool {
    match invoke.message.command() {
        "webquota_copy_key" => sync_arm!(invoke, "webquota_copy_key", AllowWin::MainOnly, res, cmd_webquota::webquota_copy_key, s, (jstr "kind")),
        "webquota_copy_remote_url" => sync_arm!(invoke, "webquota_copy_remote_url", AllowWin::MainOnly, res, cmd_webquota::webquota_copy_remote_url, s),
        "webquota_rotate_key" => sync_arm!(invoke, "webquota_rotate_key", AllowWin::MainOnly, res, cmd_webquota::webquota_rotate_key, s, (jstr "kind")),
        "webquota_set_remote" => sync_arm!(invoke, "webquota_set_remote", AllowWin::MainOnly, res, cmd_webquota::webquota_set_remote, s, (jbool "enabled")),
        "client_preview" => async_arm!(invoke, "client_preview", AllowWin::MainOrDash, cmd_webquota::client_preview, w, s, (j "target"), (j "action"), (jostr "routeRef")),
        "client_commit" => async_arm!(invoke, "client_commit", AllowWin::MainOrDash, cmd_webquota::client_commit, w, s, (jstr "planId"), (jstr "requestId")),
        "wq_plan" => sync_arm!(invoke, "wq_plan", AllowWin::DashOnly, res, cmd_webquota::wq_plan, w, s, (j "instance"), (j "action"), (j "accountRefs"), (jostr "componentRef"), (jostr "presetRef")),
        "wq_snapshot" => sync_arm!(invoke, "wq_snapshot", AllowWin::DashOnly, res, cmd_webquota::wq_snapshot, w, s, (j "instance")),
        "wq_check" => async_arm!(invoke, "wq_check", AllowWin::DashOnly, cmd_webquota::wq_check, w, s, (j "instance")),
        "webquota_preview_revert_antigravity" => async_arm!(invoke, "webquota_preview_revert_antigravity", AllowWin::MainOnly, cmd_webquota::webquota_preview_revert_antigravity, w, s, (jstr "target")),
        "env_shield_snapshot" => async_arm!(invoke, "env_shield_snapshot", AllowWin::MainOnly, cmd_env_shield::env_shield_snapshot, w, s),
        "env_shield_open_slot_capsule" => sync_arm!(invoke, "env_shield_open_slot_capsule", AllowWin::MainOnly, res, cmd_env_shield::env_shield_open_slot_capsule, w, s, (jostr "slotId"), (jostr "slot_id"), (jstr "kind")),
        "get_webquota_status" => async_arm!(invoke, "get_webquota_status", AllowWin::MainOnly, cmd_webquota::get_webquota_status, s),
        "webquota_enable" => async_arm!(invoke, "webquota_enable", AllowWin::MainOnly, cmd_webquota::webquota_enable, s, (jbool "enabled")),
        "webquota_test_prompt" => async_arm!(invoke, "webquota_test_prompt", AllowWin::MainOnly, cmd_webquota::webquota_test_prompt, s),
        "webquota_connect_antigravity" => async_arm!(invoke, "webquota_connect_antigravity", AllowWin::MainOnly, cmd_webquota::webquota_connect_antigravity, w, a, s, (jstr "target")),
        "webquota_revert_antigravity" => async_arm!(invoke, "webquota_revert_antigravity", AllowWin::MainOnly, cmd_webquota::webquota_revert_antigravity, w, a, s, (jstr "target"), (j "confirmConflicts"), (jostr "expectedSnapshotToken")),
        "webquota_restore_legacy_backup" => async_arm!(invoke, "webquota_restore_legacy_backup", AllowWin::MainOnly, cmd_webquota::webquota_restore_legacy_backup, w, a, s, (jstr "target")),
        "wq_request_approval" => async_arm!(invoke, "wq_request_approval", AllowWin::DashOnly, cmd_webquota::wq_request_approval, w, a, s, (jstr "planId")),
        "client_request_approval" => async_arm!(invoke, "client_request_approval", AllowWin::MainOrDash, cmd_webquota::client_request_approval, w, a, s, (jstr "planId")),
        "wq_apply" => async_arm!(invoke, "wq_apply", AllowWin::DashOnly, cmd_webquota::wq_apply, w, s, (jstr "planId"), (jstr "requestId")),
        "env_shield_save_node_or_chain" => async_arm!(invoke, "env_shield_save_node_or_chain", AllowWin::MainOnly, cmd_env_shield::env_shield_save_node_or_chain, w, s, (j "req")),
        "env_shield_run_check" => async_arm!(invoke, "env_shield_run_check", AllowWin::MainOnly, cmd_env_shield::env_shield_run_check, w, s, (jstr "target"), (jostr "targetCountry"), (jostr "target_country")),
        "webquota_refresh_real_quota" => async_arm!(invoke, "webquota_refresh_real_quota", AllowWin::MainOrDash, cmd_webquota::webquota_refresh_real_quota, w, s),
        _ => false,
    }
}
