use crate::commands;
use crate::state::AppRuntimeState;
use crate::AppError;
use std::sync::Arc;
use tauri::{AppHandle, Manager};

pub(crate) fn invoke_handler() -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
trait IntoIpcErr {
    fn into_ipc_err(self) -> tauri::ipc::InvokeError;
}
impl IntoIpcErr for AppError {
    #[inline(never)]
    fn into_ipc_err(self) -> tauri::ipc::InvokeError {
        self.into()
    }
}
impl IntoIpcErr for String {
    #[inline(never)]
    fn into_ipc_err(self) -> tauri::ipc::InvokeError {
        self.into()
    }
}
#[cfg(any(feature = "private-ext", all(windows, feature = "fusion-p1")))]
impl IntoIpcErr for lingo_core::ipc_error::FusionError {
    #[inline(never)]
    fn into_ipc_err(self) -> tauri::ipc::InvokeError {
        self.into()
    }
}
#[inline(never)]
fn ipc_body<T: tauri::ipc::IpcResponse>(
    v: T,
) -> Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError> {
    v.body().map_err(Into::into)
}
#[inline(always)]
fn ipc_finish<T: tauri::ipc::IpcResponse, E: IntoIpcErr>(
    res: Result<T, E>,
) -> Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError> {
    match res {
        Ok(v) => ipc_body(v),
        Err(e) => Err(e.into_ipc_err()),
    }
}
#[inline(never)]
fn respond_async_boxed(
    resolver: tauri::ipc::InvokeResolver<tauri::Wry>,
    fut: std::pin::Pin<Box<dyn std::future::Future<Output = Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError>> + Send>>,
) {
    resolver.respond_async_serialized(fut);
}
#[inline(never)]
fn respond_sync_boxed(
    resolver: tauri::ipc::InvokeResolver<tauri::Wry>,
    res: Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError>,
) {
    resolver.respond(res);
}
#[inline(never)]
fn cmd_err_key(key: &'static str) -> tauri::ipc::InvokeError {
    tauri::ipc::InvokeError::from(key)
}
#[inline(never)]
fn cmd_state<'a>(
    message: &'a tauri::ipc::InvokeMessage<tauri::Wry>,
) -> Result<tauri::State<'a, Arc<AppRuntimeState>>, tauri::ipc::InvokeError> {
    message
        .webview_ref()
        .try_state()
        .ok_or_else(|| cmd_err_key("state"))
}
#[inline(never)]
fn cmd_state_arc(
    message: &tauri::ipc::InvokeMessage<tauri::Wry>,
) -> Result<Arc<AppRuntimeState>, tauri::ipc::InvokeError> {
    cmd_state(message).map(|s| Arc::clone(s.inner()))
}
#[inline(never)]
fn cmd_app(message: &tauri::ipc::InvokeMessage<tauri::Wry>) -> AppHandle {
    message.webview().app_handle().clone()
}
#[inline(never)]
fn cmd_win(
    message: &tauri::ipc::InvokeMessage<tauri::Wry>,
) -> Result<tauri::WebviewWindow, tauri::ipc::InvokeError> {
    let empty_acl = None;
    tauri::ipc::CommandArg::from_command(tauri::ipc::CommandItem {
        plugin: None,
        name: "",
        key: "window",
        message,
        acl: &empty_acl,
    })
}
#[inline(never)]
fn cmd_json_val<'a>(
    message: &'a tauri::ipc::InvokeMessage<tauri::Wry>,
    key: &'static str,
) -> Result<&'a serde_json::Value, tauri::ipc::InvokeError> {
    match message.payload() {
        tauri::ipc::InvokeBody::Json(v) => {
            Ok(v.get(key).unwrap_or(&serde_json::Value::Null))
        }
        tauri::ipc::InvokeBody::Raw(_) => {
            Err(tauri::ipc::InvokeError::from("expected json payload"))
        }
    }
}
#[inline(never)]
fn cmd_de_err(e: serde_json::Error) -> tauri::ipc::InvokeError {
    tauri::ipc::InvokeError::from_error(e)
}
#[inline(never)]
fn cmd_json_bytes(
    message: &tauri::ipc::InvokeMessage<tauri::Wry>,
    key: &'static str,
) -> Result<Vec<u8>, tauri::ipc::InvokeError> {
    serde_json::to_vec(cmd_json_val(message, key)?).map_err(cmd_de_err)
}
fn cmd_arg<T: serde::de::DeserializeOwned>(
    message: &tauri::ipc::InvokeMessage<tauri::Wry>,
    key: &'static str,
) -> Result<T, tauri::ipc::InvokeError> {
    serde_json::from_slice(&cmd_json_bytes(message, key)?).map_err(cmd_de_err)
}
#[inline(never)]
fn cmd_str(
    message: &tauri::ipc::InvokeMessage<tauri::Wry>,
    key: &'static str,
) -> Result<String, tauri::ipc::InvokeError> {
    cmd_json_val(message, key)?
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| cmd_err_key(key))
}
#[inline(never)]
fn cmd_ostr(
    message: &tauri::ipc::InvokeMessage<tauri::Wry>,
    key: &'static str,
) -> Result<Option<String>, tauri::ipc::InvokeError> {
    match cmd_json_val(message, key)? {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::String(s) => Ok(Some(s.clone())),
        _ => Err(cmd_err_key(key)),
    }
}
#[inline(never)]
fn cmd_bool(
    message: &tauri::ipc::InvokeMessage<tauri::Wry>,
    key: &'static str,
) -> Result<bool, tauri::ipc::InvokeError> {
    cmd_json_val(message, key)?
        .as_bool()
        .ok_or_else(|| cmd_err_key(key))
}
macro_rules! cmd_val_expr {
    ($msg:ident, $cmd:literal, s) => { cmd_state(&$msg)? };
    ($msg:ident, $cmd:literal, a) => { cmd_app(&$msg) };
    ($msg:ident, $cmd:literal, w) => { cmd_win(&$msg)? };
    ($msg:ident, $cmd:literal, (jstr $k:literal)) => { cmd_str(&$msg, $k)? };
    ($msg:ident, $cmd:literal, (jostr $k:literal)) => { cmd_ostr(&$msg, $k)? };
    ($msg:ident, $cmd:literal, (jbool $k:literal)) => { cmd_bool(&$msg, $k)? };
    ($msg:ident, $cmd:literal, (j $k:literal)) => { cmd_arg(&$msg, $k)? };
}
macro_rules! sync_arm {
    ($invoke:ident, $cmd:literal, res, $func:path $(, $arg:tt)*) => {{
        #[allow(unused_variables)]
        let tauri::ipc::Invoke { message, resolver, acl: _ } = $invoke;
        let out = (|| -> Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError> {
            let res = $func($(cmd_val_expr!(message, $cmd, $arg),)*);
            ipc_finish(res)
        })();
        respond_sync_boxed(resolver, out);
        return true;
    }};
    ($invoke:ident, $cmd:literal, val, $func:path $(, $arg:tt)*) => {{
        #[allow(unused_variables)]
        let tauri::ipc::Invoke { message, resolver, acl: _ } = $invoke;
        let out = (|| -> Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError> {
            let v = $func($(cmd_val_expr!(message, $cmd, $arg),)*);
            ipc_body(v)
        })();
        respond_sync_boxed(resolver, out);
        return true;
    }};
}
macro_rules! cmd_async_expr {
    ($msg:ident, $cmd:literal, s) => { cmd_state_arc(&$msg)? };
    ($msg:ident, $cmd:literal, a) => { cmd_app(&$msg) };
    ($msg:ident, $cmd:literal, w) => { cmd_win(&$msg)? };
    ($msg:ident, $cmd:literal, (jstr $k:literal)) => { cmd_str(&$msg, $k)? };
    ($msg:ident, $cmd:literal, (jostr $k:literal)) => { cmd_ostr(&$msg, $k)? };
    ($msg:ident, $cmd:literal, (jbool $k:literal)) => { cmd_bool(&$msg, $k)? };
    ($msg:ident, $cmd:literal, (j $k:literal)) => { cmd_arg(&$msg, $k)? };
}
macro_rules! async_arm {
    ($invoke:ident, $cmd:literal, $func:path $(, $arg:tt)*) => {{
        #[allow(unused_variables)]
        let tauri::ipc::Invoke { message, resolver, acl: _ } = $invoke;
        match (|| -> Result<_, tauri::ipc::InvokeError> {
            Ok($func($(cmd_async_expr!(message, $cmd, $arg),)*))
        })() {
            Ok(fut) => respond_async_boxed(
                resolver,
                Box::pin(async move { ipc_finish(fut.await) }),
            ),
            Err(err) => respond_sync_boxed(resolver, Err(err)),
        }
        return true;
    }};
}
move |invoke: tauri::ipc::Invoke<tauri::Wry>| -> bool {
    match invoke.message.command() {
        "get_app_state" => sync_arm!(invoke, "get_app_state", val, commands::get_app_state, s),
        "toggle_workspace_readonly" => sync_arm!(invoke, "toggle_workspace_readonly", res, commands::toggle_workspace_readonly, a, s, (jbool "readOnly")),
        "release_kill_switch" => sync_arm!(invoke, "release_kill_switch", val, commands::release_kill_switch, a, s),
        "save_settings" => sync_arm!(invoke, "save_settings", res, commands::save_settings, a, s, (j "payload")),
        "start_oauth_pairing" => sync_arm!(invoke, "start_oauth_pairing", val, commands::start_oauth_pairing, s, (j "ttlSecs")),
        "revoke_oauth_client" => sync_arm!(invoke, "revoke_oauth_client", val, commands::revoke_oauth_client, s, (jstr "clientId")),
        "get_pending_approval" => sync_arm!(invoke, "get_pending_approval", val, commands::get_pending_approval, s),
        "clear_ball_custom_skin" => sync_arm!(invoke, "clear_ball_custom_skin", val, commands::clear_ball_custom_skin, a),
        "set_ball_custom_skin" => sync_arm!(invoke, "set_ball_custom_skin", res, commands::set_ball_custom_skin, a, (jstr "dataUrl")),
        "resolve_approval" => sync_arm!(invoke, "resolve_approval", res, commands::resolve_approval, a, s, (jstr "id"), (jbool "approved"), (jbool "rememberSession"), (jostr "editedCommand"), (j "trustWorkspace"), (jostr "allowSimilarPrefix"), (jostr "grantMode")),
        "set_workspace_trust" => sync_arm!(invoke, "set_workspace_trust", res, commands::set_workspace_trust, a, s, (jbool "trusted")),
        "set_workspace_full_auto" => sync_arm!(invoke, "set_workspace_full_auto", res, commands::set_workspace_full_auto, a, s, (jbool "enabled"), (jostr "workspaceId")),
        "focus_approval_window" => sync_arm!(invoke, "focus_approval_window", val, commands::focus_approval_window, a, s),
        "undo_checkpoint" => async_arm!(invoke, "undo_checkpoint", commands::undo_checkpoint, s, (jostr "checkpointId"), (j "recentMinutes")),
        "set_ball_stealth_options" => sync_arm!(invoke, "set_ball_stealth_options", res, commands::set_ball_stealth_options, a, s, (j "stealth")),
        "begin_ball_drag" => sync_arm!(invoke, "begin_ball_drag", res, commands::begin_ball_drag, a, s),
        "update_ball_drag" => sync_arm!(invoke, "update_ball_drag", res, commands::update_ball_drag, a, (j "dx"), (j "dy")),
        "end_ball_drag" => sync_arm!(invoke, "end_ball_drag", res, commands::end_ball_drag, a, s),
        "show_ball_context_menu" => sync_arm!(invoke, "show_ball_context_menu", res, commands::show_ball_context_menu, a, s),
        "remove_workspace_folder" => sync_arm!(invoke, "remove_workspace_folder", res, commands::remove_workspace_folder, a, s, (j "path")),
        "open_path_in_explorer" => sync_arm!(invoke, "open_path_in_explorer", res, commands::open_path_in_explorer, a, s, (jstr "target")),
        "reset_mcp_token" => sync_arm!(invoke, "reset_mcp_token", res, commands::reset_mcp_token, a, s),
        "get_recent_logs" => sync_arm!(invoke, "get_recent_logs", val, commands::get_recent_logs, s),
        "get_autostart" => sync_arm!(invoke, "get_autostart", val, commands::get_autostart, a),
        "set_autostart" => sync_arm!(invoke, "set_autostart", res, commands::set_autostart, a, (jbool "enabled")),
        "get_token_stats" => sync_arm!(invoke, "get_token_stats", val, commands::get_token_stats, s),
        "get_workspace_rules" => sync_arm!(invoke, "get_workspace_rules", res, commands::get_workspace_rules, s),
        "save_workspace_rules" => sync_arm!(invoke, "save_workspace_rules", res, commands::save_workspace_rules, s, (jstr "ignore_text"), (jstr "rules_text")),
        "quit_app" => sync_arm!(invoke, "quit_app", val, commands::quit_app, a),
        "get_monitor_snapshot" => sync_arm!(invoke, "get_monitor_snapshot", val, commands::get_monitor_snapshot, s),
        "set_window_behavior" => sync_arm!(invoke, "set_window_behavior", res, commands::set_window_behavior, a, s, (j "behavior")),
        "update_appearance" => sync_arm!(invoke, "update_appearance", res, commands::update_appearance, a, s, (j "appearance")),
        "update_monitor_config" => sync_arm!(invoke, "update_monitor_config", res, commands::update_monitor_config, a, s, (j "patch")),
        "set_toggle_shortcut" => sync_arm!(invoke, "set_toggle_shortcut", res, commands::set_toggle_shortcut, a, s, (jstr "shortcut")),
        "set_edge_dock" => sync_arm!(invoke, "set_edge_dock", res, commands::set_edge_dock, a, s, (jbool "enabled"), (jostr "side")),
        "set_auto_reconnect_tunnel" => sync_arm!(invoke, "set_auto_reconnect_tunnel", res, commands::set_auto_reconnect_tunnel, s, (jbool "enabled")),
        "open_dashboard_window" => sync_arm!(invoke, "open_dashboard_window", res, commands::open_dashboard_window, a, (jostr "initialTab"), (jostr "modelHint")),
        "close_dashboard_window" => sync_arm!(invoke, "close_dashboard_window", res, commands::close_dashboard_window, a),
        "list_fingerprint_baselines" => async_arm!(invoke, "list_fingerprint_baselines", commands::list_fingerprint_baselines, s),
        "save_fingerprint_baseline" => async_arm!(invoke, "save_fingerprint_baseline", commands::save_fingerprint_baseline, s, (jstr "name"), (j "report")),
        "delete_fingerprint_baseline" => async_arm!(invoke, "delete_fingerprint_baseline", commands::delete_fingerprint_baseline, s, (jstr "baselineId")),
        "list_saved_relays" => sync_arm!(invoke, "list_saved_relays", val, commands::list_saved_relays, s),
        "save_relay_station" => sync_arm!(invoke, "save_relay_station", res, commands::save_relay_station, s, (jostr "id"), (jstr "name"), (jostr "protocol"), (jstr "baseUrl"), (jostr "apiKey"), (jostr "defaultModel")),
        "delete_saved_relay" => sync_arm!(invoke, "delete_saved_relay", res, commands::delete_saved_relay, s, (jstr "id")),
        "record_saved_relay_result" => sync_arm!(invoke, "record_saved_relay_result", res, commands::record_saved_relay_result, s, (jstr "id"), (jstr "verdict"), (j "score"), (jstr "model")),
        "rollback_session" => async_arm!(invoke, "rollback_session", commands::rollback_session, s, (j "checkpointIds")),
        "get_bridge_quiz_prompt" => sync_arm!(invoke, "get_bridge_quiz_prompt", val, commands::get_bridge_quiz_prompt, s, (jostr "targetName")),
        "get_ball_menu_state" => sync_arm!(invoke, "get_ball_menu_state", val, commands::get_ball_menu_state, s),
        "run_ball_menu_action" => sync_arm!(invoke, "run_ball_menu_action", res, commands::run_ball_menu_action, a, s, (jstr "action")),
        "save_hub_services" => sync_arm!(invoke, "save_hub_services", res, commands::save_hub_services, s, (j "services")),
        "generate_qr_svg_cmd" => sync_arm!(invoke, "generate_qr_svg_cmd", res, commands::generate_qr_svg_cmd, (jstr "content")),
        "copy_text_clipboard" => sync_arm!(invoke, "copy_text_clipboard", res, commands::copy_text_clipboard, (jstr "text")),
        "open_external_url" => sync_arm!(invoke, "open_external_url", res, commands::open_external_url, a, (jstr "url")),
        "list_recent_checkpoints" => sync_arm!(invoke, "list_recent_checkpoints", val, commands::list_recent_checkpoints, s, (j "limit")),
        "copy_portable_to_desktop_cmd" => async_arm!(invoke, "copy_portable_to_desktop_cmd", commands::copy_portable_to_desktop_cmd, s),
        "export_redacted_diagnostics_cmd" => async_arm!(invoke, "export_redacted_diagnostics_cmd", commands::export_redacted_diagnostics_cmd, s, (jostr "netDiagNote")),
        "get_remote_config_state" => sync_arm!(invoke, "get_remote_config_state", val, commands::get_remote_config_state, s),
        "get_background_image" => sync_arm!(invoke, "get_background_image", res, commands::get_background_image, s),
        "set_background_image" => sync_arm!(invoke, "set_background_image", res, commands::set_background_image, a, s, (jostr "dataUrl")),
        "revoke_command_prefix" => sync_arm!(invoke, "revoke_command_prefix", res, commands::revoke_command_prefix, a, s, (jstr "workspaceId"), (jstr "prefix")),
        "show_main_panel" => sync_arm!(invoke, "show_main_panel", val, commands::show_main_panel, a),
        "get_gemini_bridge_status" => sync_arm!(invoke, "get_gemini_bridge_status", val, commands::get_gemini_bridge_status, s),
        "issue_gemini_path_token" => sync_arm!(invoke, "issue_gemini_path_token", res, commands::issue_gemini_path_token, s),
        "revoke_gemini_path_token" => sync_arm!(invoke, "revoke_gemini_path_token", val, commands::revoke_gemini_path_token, s),
        "register_gemini_extension_host" => sync_arm!(invoke, "register_gemini_extension_host", res, commands::register_gemini_extension_host, (jstr "browser"), (jstr "extensionId")),
        "open_gemini_extension_folder" => sync_arm!(invoke, "open_gemini_extension_folder", res, commands::open_gemini_extension_folder),
        "list_owner_notes" => sync_arm!(invoke, "list_owner_notes", val, commands::list_owner_notes, s),
        "cancel_owner_note" => sync_arm!(invoke, "cancel_owner_note", val, commands::cancel_owner_note, s, (jstr "id")),
        "enqueue_owner_note" => sync_arm!(invoke, "enqueue_owner_note", res, commands::enqueue_owner_note, s, (jostr "clientTag"), (jstr "message"), (jostr "mode")),
        #[cfg(feature = "private-ext")] "webquota_copy_key" => sync_arm!(invoke, "webquota_copy_key", res, commands::webquota_copy_key, s, (jstr "kind")),
        #[cfg(feature = "private-ext")] "webquota_copy_remote_url" => sync_arm!(invoke, "webquota_copy_remote_url", res, commands::webquota_copy_remote_url, s),
        #[cfg(feature = "private-ext")] "webquota_rotate_key" => sync_arm!(invoke, "webquota_rotate_key", res, commands::webquota_rotate_key, s, (jstr "kind")),
        #[cfg(feature = "private-ext")] "webquota_set_remote" => sync_arm!(invoke, "webquota_set_remote", res, commands::webquota_set_remote, s, (jbool "enabled")),
        #[cfg(feature = "private-ext")] "client_preview" => async_arm!(invoke, "client_preview", commands::client_preview, w, s, (j "target"), (j "action"), (jostr "routeRef")),
        #[cfg(feature = "private-ext")] "client_commit" => async_arm!(invoke, "client_commit", commands::client_commit, w, s, (jstr "planId"), (jstr "requestId")),
        #[cfg(feature = "private-ext")] "wq_plan" => sync_arm!(invoke, "wq_plan", res, commands::wq_plan, w, s, (j "instance"), (j "action"), (j "accountRefs"), (jostr "componentRef"), (jostr "presetRef")),
        #[cfg(feature = "private-ext")] "wq_snapshot" => sync_arm!(invoke, "wq_snapshot", res, commands::wq_snapshot, w, s, (j "instance")),
        #[cfg(feature = "private-ext")] "wq_check" => async_arm!(invoke, "wq_check", commands::wq_check, w, s, (j "instance")),
        #[cfg(feature = "private-ext")] "webquota_preview_revert_antigravity" => async_arm!(invoke, "webquota_preview_revert_antigravity", commands::webquota_preview_revert_antigravity, w, s, (jstr "target")),
        #[cfg(feature = "private-ext")] "env_shield_snapshot" => async_arm!(invoke, "env_shield_snapshot", commands::env_shield_snapshot, w, s),
        "dismiss_last_crash_cmd" => sync_arm!(invoke, "dismiss_last_crash_cmd", res, commands::dismiss_last_crash_cmd, w, s),
        #[cfg(feature = "private-ext")] "env_shield_open_slot_capsule" => sync_arm!(invoke, "env_shield_open_slot_capsule", res, commands::env_shield_open_slot_capsule, w, s, (jostr "slotId"), (jostr "slot_id"), (jstr "kind")),
        #[cfg(all(windows, feature = "fusion-p1"))] "cage_candidate" => sync_arm!(invoke, "cage_candidate", res, commands::cage_candidate, w),
        "switch_workspace" => async_arm!(invoke, "switch_workspace", commands::switch_workspace, a, s, (jstr "newRoot"), (jbool "terminateOldJobs")),
        "trigger_kill_switch" => async_arm!(invoke, "trigger_kill_switch", commands::trigger_kill_switch, a, s),
        "start_tunnel" => async_arm!(invoke, "start_tunnel", commands::start_tunnel, a, s, (j "kind")),
        "stop_tunnel" => async_arm!(invoke, "stop_tunnel", commands::stop_tunnel, a, s),
        "run_net_diag" => async_arm!(invoke, "run_net_diag", commands::run_net_diag, s),
        "pick_shortcut_target" => async_arm!(invoke, "pick_shortcut_target", commands::pick_shortcut_target, a, (jstr "mode")),
        "expand_ball_window" => async_arm!(invoke, "expand_ball_window", commands::expand_ball_window, a, s, (jbool "expanded"), (j "togglePanel")),
        "add_workspace_folder" => async_arm!(invoke, "add_workspace_folder", commands::add_workspace_folder, a, s),
        "workspace_checks" => async_arm!(invoke, "workspace_checks", commands::workspace_checks, s),
        "pick_workspace_folder" => async_arm!(invoke, "pick_workspace_folder", commands::pick_workspace_folder, a, s),
        "apply_legacy_import" => async_arm!(invoke, "apply_legacy_import", commands::apply_legacy_import, a, s, (jostr "legacyPath")),
        "refresh_monitor_usage" => async_arm!(invoke, "refresh_monitor_usage", commands::refresh_monitor_usage, a, s, (j "force")),
        "clear_tokscale_cache" => async_arm!(invoke, "clear_tokscale_cache", commands::clear_tokscale_cache, a, s),
        "set_monitor_fast_scan_mode" => async_arm!(invoke, "set_monitor_fast_scan_mode", commands::set_monitor_fast_scan_mode, a, s, (jbool "enabled")),
        "mute_limit_provider" => async_arm!(invoke, "mute_limit_provider", commands::mute_limit_provider, a, s, (jstr "providerId"), (jbool "muted")),
        "refresh_limits" => async_arm!(invoke, "refresh_limits", commands::refresh_limits, a, s, (jostr "providerId")),
        "set_limit_credential" => async_arm!(invoke, "set_limit_credential", commands::set_limit_credential, a, s, (jstr "providerId"), (jstr "secret"), (jostr "baseUrl")),
        "discover_fingerprint_endpoints" => async_arm!(invoke, "discover_fingerprint_endpoints", commands::discover_fingerprint_endpoints),
        "list_fingerprint_models" => async_arm!(invoke, "list_fingerprint_models", commands::list_fingerprint_models, s, (j "request")),
        "run_model_fingerprint" => async_arm!(invoke, "run_model_fingerprint", commands::run_model_fingerprint, s, (j "request")),
        "run_model_speed_test" => async_arm!(invoke, "run_model_speed_test", commands::run_model_speed_test, s, (j "req")),
        "check_fingerprint_endpoints_health" => async_arm!(invoke, "check_fingerprint_endpoints_health", commands::check_fingerprint_endpoints_health, s, (j "force")),
        "get_activity_sessions" => async_arm!(invoke, "get_activity_sessions", commands::get_activity_sessions, s, (j "limit")),
        "export_usage_report" => async_arm!(invoke, "export_usage_report", commands::export_usage_report, a, s, (jstr "format"), (j "period")),
        "get_bridge_peers" => async_arm!(invoke, "get_bridge_peers", commands::get_bridge_peers, s),
        "evaluate_bridge_quiz" => async_arm!(invoke, "evaluate_bridge_quiz", commands::evaluate_bridge_quiz, a, s, (jstr "peerName"), (jstr "rawAnswer")),
        "list_bridge_quiz_reports" => async_arm!(invoke, "list_bridge_quiz_reports", commands::list_bridge_quiz_reports, s),
        "get_hub_snapshot" => async_arm!(invoke, "get_hub_snapshot", commands::get_hub_snapshot, s, (j "force")),
        "hub_service_action" => async_arm!(invoke, "hub_service_action", commands::hub_service_action, a, s, (jstr "serviceId"), (jstr "action")),
        "hub_helper_action" => async_arm!(invoke, "hub_helper_action", commands::hub_helper_action, a, s, (jstr "action")),
        "hub_adb_connect" => async_arm!(invoke, "hub_adb_connect", commands::hub_adb_connect, s, (jstr "addr"), (jostr "pairCode")),
        "hub_adb_usb_to_wireless" => async_arm!(invoke, "hub_adb_usb_to_wireless", commands::hub_adb_usb_to_wireless, s),
        "hub_start_lan_gate" => async_arm!(invoke, "hub_start_lan_gate", commands::hub_start_lan_gate, s, (jstr "serviceId")),
        "hub_stop_lan_gate" => async_arm!(invoke, "hub_stop_lan_gate", commands::hub_stop_lan_gate, s, (jstr "serviceId")),
        "hub_probe_url" => async_arm!(invoke, "hub_probe_url", commands::hub_probe_url, s, (jstr "url")),
        "hub_one_click_connect" => async_arm!(invoke, "hub_one_click_connect", commands::hub_one_click_connect, s, (jstr "serviceId"), (j "preferPublic")),
        "check_app_update_cmd" => async_arm!(invoke, "check_app_update_cmd", commands::check_app_update_cmd, a, s),
        "refresh_remote_config" => async_arm!(invoke, "refresh_remote_config", commands::refresh_remote_config, a, s),
        "get_away_readiness_env" => async_arm!(invoke, "get_away_readiness_env", commands::get_away_readiness_env, s),
        "get_pinky_status" => async_arm!(invoke, "get_pinky_status", commands::get_pinky_status, s),
        "set_pinky_bridge_enabled" => async_arm!(invoke, "set_pinky_bridge_enabled", commands::set_pinky_bridge_enabled, s, (jbool "enabled")),
        "save_pinky_agent_token" => async_arm!(invoke, "save_pinky_agent_token", commands::save_pinky_agent_token, s, (jstr "token")),
        "launch_pinky_app" => async_arm!(invoke, "launch_pinky_app", commands::launch_pinky_app),
        #[cfg(feature = "private-ext")] "get_webquota_status" => async_arm!(invoke, "get_webquota_status", commands::get_webquota_status, s),
        #[cfg(feature = "private-ext")] "webquota_enable" => async_arm!(invoke, "webquota_enable", commands::webquota_enable, s, (jbool "enabled")),
        #[cfg(feature = "private-ext")] "webquota_test_prompt" => async_arm!(invoke, "webquota_test_prompt", commands::webquota_test_prompt, s),
        #[cfg(feature = "private-ext")] "webquota_connect_antigravity" => async_arm!(invoke, "webquota_connect_antigravity", commands::webquota_connect_antigravity, w, a, s, (jstr "target")),
        #[cfg(feature = "private-ext")] "webquota_revert_antigravity" => async_arm!(invoke, "webquota_revert_antigravity", commands::webquota_revert_antigravity, w, a, s, (jstr "target"), (j "confirmConflicts"), (jostr "expectedSnapshotToken")),
        #[cfg(feature = "private-ext")] "webquota_restore_legacy_backup" => async_arm!(invoke, "webquota_restore_legacy_backup", commands::webquota_restore_legacy_backup, w, a, s, (jstr "target")),
        #[cfg(feature = "private-ext")] "wq_request_approval" => async_arm!(invoke, "wq_request_approval", commands::wq_request_approval, w, a, s, (jstr "planId")),
        #[cfg(feature = "private-ext")] "client_request_approval" => async_arm!(invoke, "client_request_approval", commands::client_request_approval, w, a, s, (jstr "planId")),
        #[cfg(feature = "private-ext")] "wq_apply" => async_arm!(invoke, "wq_apply", commands::wq_apply, w, s, (jstr "planId"), (jstr "requestId")),
        #[cfg(feature = "private-ext")] "env_shield_save_node_or_chain" => async_arm!(invoke, "env_shield_save_node_or_chain", commands::env_shield_save_node_or_chain, w, s, (j "req")),
        #[cfg(feature = "private-ext")] "env_shield_run_check" => async_arm!(invoke, "env_shield_run_check", commands::env_shield_run_check, w, s, (jstr "target"), (jostr "targetCountry"), (jostr "target_country")),
        #[cfg(feature = "private-ext")] "webquota_refresh_real_quota" => async_arm!(invoke, "webquota_refresh_real_quota", commands::webquota_refresh_real_quota, w, s),
        "get_engine_versions_cmd" => async_arm!(invoke, "get_engine_versions_cmd", commands::get_engine_versions_cmd, w, s),
        "upgrade_engine_binary_cmd" => async_arm!(invoke, "upgrade_engine_binary_cmd", commands::upgrade_engine_binary_cmd, w, s, (jstr "engineId")),
        "export_diagnostic_bundle_cmd" => async_arm!(invoke, "export_diagnostic_bundle_cmd", commands::export_diagnostic_bundle_cmd, w, s, (jostr "netDiagNote")),
        #[cfg(all(windows, feature = "fusion-p1"))] "cage_status_once" => async_arm!(invoke, "cage_status_once", commands::cage_status_once, w, s),
        _ => false,
    }
}
}
