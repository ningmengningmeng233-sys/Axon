use crate::commands;
use crate::state::AppRuntimeState;
use crate::AppError;
use std::sync::Arc;
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AllowWin {
    /// 仅主控制面板 (`main`)
    MainOnly,
    /// 仅独立仪表板 (`dashboard`)
    DashOnly,
    /// 主控制面板或独立仪表板 (`main` | `dashboard`)
    MainOrDash,
    /// 仅审批确认弹窗 (`approve`)
    ApproveOnly,
    /// 仅悬浮球 (`ball`)
    BallOnly,
    /// 仅悬浮球右键菜单 (`ball-menu`)
    BallMenuOnly,
    /// 悬浮球或悬浮球右键菜单 (`ball` | `ball-menu`)
    BallOrMenu,
    /// 仅边缘停靠栏 (`edge-dock`)
    EdgeDockOnly,
    /// 主控制面板或悬浮球 (`main` | `ball`)
    MainOrBall,
    /// 主控制面板或悬浮球右键菜单 (`main` | `ball-menu`)
    MainOrBallMenu,
    /// 主控制面板、仪表板或悬浮球右键菜单 (`main` | `dashboard` | `ball-menu`)
    MainOrDashOrBallMenu,
    /// 主控制面板、悬浮球或边缘停靠栏 (`main` | `ball` | `edge-dock`)
    MainOrBallOrDock,
    /// 除审批窗外的业务窗口 (`main` | `dashboard` | `ball` | `ball-menu` | `edge-dock`)
    AnyNonApprove,
    /// 全部已声明的内置应用窗口 (`main` | `dashboard` | `ball` | `ball-menu` | `edge-dock` | `approve`)
    AnyAppWindow,
}

#[inline]
pub(crate) fn is_window_allowed(label: &str, policy: AllowWin) -> bool {
    match policy {
        AllowWin::MainOnly => label == "main",
        AllowWin::DashOnly => label == "dashboard",
        AllowWin::MainOrDash => matches!(label, "main" | "dashboard"),
        AllowWin::ApproveOnly => label == "approve",
        AllowWin::BallOnly => label == "ball",
        AllowWin::BallMenuOnly => label == "ball-menu",
        AllowWin::BallOrMenu => matches!(label, "ball" | "ball-menu"),
        AllowWin::EdgeDockOnly => label == "edge-dock",
        AllowWin::MainOrBall => matches!(label, "main" | "ball"),
        AllowWin::MainOrBallMenu => matches!(label, "main" | "ball-menu"),
        AllowWin::MainOrDashOrBallMenu => matches!(label, "main" | "dashboard" | "ball-menu"),
        AllowWin::MainOrBallOrDock => matches!(label, "main" | "ball" | "edge-dock"),
        AllowWin::AnyNonApprove => matches!(
            label,
            "main" | "dashboard" | "ball" | "ball-menu" | "edge-dock"
        ),
        AllowWin::AnyAppWindow => matches!(
            label,
            "main" | "dashboard" | "ball" | "ball-menu" | "edge-dock" | "approve"
        ),
    }
}

/// Narrow payload-scoped allow check for `ball` Shift+Wheel persisting `ball_opacity`.
/// Rejects any payload that contains any field other than `ball_opacity` (or non-integer opacity).
pub(crate) fn is_ball_opacity_only_settings_payload(payload: &serde_json::Value) -> bool {
    let Some(obj) = payload.as_object() else {
        return false;
    };
    let mut saw_opacity = false;
    for (k, v) in obj {
        if k == "ball_opacity" {
            if !v.is_u64() {
                return false;
            }
            saw_opacity = true;
        } else if !v.is_null() {
            return false;
        }
    }
    saw_opacity
}

/// Pure ACL evaluation used both by the runtime dispatcher and unit tests.
pub(crate) fn is_ipc_request_allowed(
    label: &str,
    cmd: &str,
    policy: AllowWin,
    save_settings_payload: Option<&serde_json::Value>,
) -> bool {
    if is_window_allowed(label, policy) {
        return true;
    }
    if cmd == "save_settings" && label == "ball" {
        if let Some(payload) = save_settings_payload {
            if is_ball_opacity_only_settings_payload(payload) {
                return true;
            }
        }
    }
    false
}

pub(crate) trait IntoIpcErr {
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

impl IntoIpcErr for axon_core::ipc_error::FusionError {
    #[inline(never)]
    fn into_ipc_err(self) -> tauri::ipc::InvokeError {
        self.into()
    }
}

#[inline(never)]
pub(crate) fn ipc_body<T: tauri::ipc::IpcResponse>(
    v: T,
) -> Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError> {
    v.body().map_err(Into::into)
}

#[inline(always)]
pub(crate) fn ipc_finish<T: tauri::ipc::IpcResponse, E: IntoIpcErr>(
    res: Result<T, E>,
) -> Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError> {
    match res {
        Ok(v) => ipc_body(v),
        Err(e) => Err(e.into_ipc_err()),
    }
}

#[inline(never)]
pub(crate) fn respond_async_boxed(
    resolver: tauri::ipc::InvokeResolver<tauri::Wry>,
    fut: std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError>,
                > + Send,
        >,
    >,
) {
    resolver.respond_async_serialized(fut);
}

#[inline(never)]
pub(crate) fn respond_sync_boxed(
    resolver: tauri::ipc::InvokeResolver<tauri::Wry>,
    res: Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError>,
) {
    resolver.respond(res);
}

#[inline(never)]
pub(crate) fn cmd_err_key(key: &'static str) -> tauri::ipc::InvokeError {
    tauri::ipc::InvokeError::from(key)
}

#[inline(never)]
pub(crate) fn cmd_state<'a>(
    message: &'a tauri::ipc::InvokeMessage<tauri::Wry>,
) -> Result<tauri::State<'a, Arc<AppRuntimeState>>, tauri::ipc::InvokeError> {
    message
        .webview_ref()
        .try_state()
        .ok_or_else(|| cmd_err_key("state"))
}

#[inline(never)]
pub(crate) fn cmd_state_arc(
    message: &tauri::ipc::InvokeMessage<tauri::Wry>,
) -> Result<Arc<AppRuntimeState>, tauri::ipc::InvokeError> {
    cmd_state(message).map(|s| Arc::clone(s.inner()))
}

#[inline(never)]
pub(crate) fn cmd_app(message: &tauri::ipc::InvokeMessage<tauri::Wry>) -> AppHandle {
    message.webview().app_handle().clone()
}

#[inline(never)]
pub(crate) fn cmd_win(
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
pub(crate) fn cmd_json_val<'a>(
    message: &'a tauri::ipc::InvokeMessage<tauri::Wry>,
    key: &'static str,
) -> Result<&'a serde_json::Value, tauri::ipc::InvokeError> {
    match message.payload() {
        tauri::ipc::InvokeBody::Json(v) => Ok(v.get(key).unwrap_or(&serde_json::Value::Null)),
        tauri::ipc::InvokeBody::Raw(_) => {
            Err(tauri::ipc::InvokeError::from("expected json payload"))
        }
    }
}

#[inline(never)]
pub(crate) fn verify_ipc_window_acl(
    message: &tauri::ipc::InvokeMessage<tauri::Wry>,
    cmd: &'static str,
    policy: AllowWin,
) -> Result<(), tauri::ipc::InvokeError> {
    let label = message.webview_ref().label();
    let settings_payload = if cmd == "save_settings" && label == "ball" {
        cmd_json_val(message, "payload").ok()
    } else {
        None
    };
    if is_ipc_request_allowed(label, cmd, policy, settings_payload) {
        return Ok(());
    }
    Err(
        AppError::Security(format!("窗口 '{}' 无权调用命令 '{}'", label, cmd))
            .into_ipc_err(),
    )
}

#[inline(never)]
pub(crate) fn cmd_de_err(e: serde_json::Error) -> tauri::ipc::InvokeError {
    tauri::ipc::InvokeError::from_error(e)
}

#[inline(never)]
pub(crate) fn cmd_json_bytes(
    message: &tauri::ipc::InvokeMessage<tauri::Wry>,
    key: &'static str,
) -> Result<Vec<u8>, tauri::ipc::InvokeError> {
    serde_json::to_vec(cmd_json_val(message, key)?).map_err(cmd_de_err)
}

pub(crate) fn cmd_arg<T: serde::de::DeserializeOwned>(
    message: &tauri::ipc::InvokeMessage<tauri::Wry>,
    key: &'static str,
) -> Result<T, tauri::ipc::InvokeError> {
    serde_json::from_slice(&cmd_json_bytes(message, key)?).map_err(cmd_de_err)
}

#[inline(never)]
pub(crate) fn cmd_str(
    message: &tauri::ipc::InvokeMessage<tauri::Wry>,
    key: &'static str,
) -> Result<String, tauri::ipc::InvokeError> {
    cmd_json_val(message, key)?
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| cmd_err_key(key))
}

#[inline(never)]
pub(crate) fn cmd_ostr(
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
pub(crate) fn cmd_ostr_either(
    message: &tauri::ipc::InvokeMessage<tauri::Wry>,
    primary_key: &'static str,
    alias_key: &'static str,
) -> Result<Option<String>, tauri::ipc::InvokeError> {
    if let Some(v) = cmd_ostr(message, primary_key)? {
        return Ok(Some(v));
    }
    cmd_ostr(message, alias_key)
}

#[inline(never)]
pub(crate) fn cmd_bool(
    message: &tauri::ipc::InvokeMessage<tauri::Wry>,
    key: &'static str,
) -> Result<bool, tauri::ipc::InvokeError> {
    cmd_json_val(message, key)?
        .as_bool()
        .ok_or_else(|| cmd_err_key(key))
}

macro_rules! cmd_val_expr {
    ($msg:ident, $cmd:literal, s) => { $crate::ipc::cmd_state(&$msg)? };
    ($msg:ident, $cmd:literal, a) => { $crate::ipc::cmd_app(&$msg) };
    ($msg:ident, $cmd:literal, w) => { $crate::ipc::cmd_win(&$msg)? };
    ($msg:ident, $cmd:literal, (jstr $k:literal)) => { $crate::ipc::cmd_str(&$msg, $k)? };
    ($msg:ident, $cmd:literal, (jostr $k:literal)) => { $crate::ipc::cmd_ostr(&$msg, $k)? };
    ($msg:ident, $cmd:literal, (jostr2 $k1:literal $k2:literal)) => { $crate::ipc::cmd_ostr_either(&$msg, $k1, $k2)? };
    ($msg:ident, $cmd:literal, (jbool $k:literal)) => { $crate::ipc::cmd_bool(&$msg, $k)? };
    ($msg:ident, $cmd:literal, (j $k:literal)) => { $crate::ipc::cmd_arg(&$msg, $k)? };
}

macro_rules! sync_arm {
    ($invoke:ident, $cmd:literal, $policy:expr, res, $func:path $(, $arg:tt)*) => {{
        #[allow(unused_variables)]
        let tauri::ipc::Invoke { message, resolver, acl: _ } = $invoke;
        let out = (|| -> Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError> {
            $crate::ipc::verify_ipc_window_acl(&message, $cmd, $policy)?;
            let res = $func($($crate::ipc::cmd_val_expr!(message, $cmd, $arg),)*);
            $crate::ipc::ipc_finish(res)
        })();
        $crate::ipc::respond_sync_boxed(resolver, out);
        return true;
    }};
    ($invoke:ident, $cmd:literal, $policy:expr, val, $func:path $(, $arg:tt)*) => {{
        #[allow(unused_variables)]
        let tauri::ipc::Invoke { message, resolver, acl: _ } = $invoke;
        let out = (|| -> Result<tauri::ipc::InvokeResponseBody, tauri::ipc::InvokeError> {
            $crate::ipc::verify_ipc_window_acl(&message, $cmd, $policy)?;
            let v = $func($($crate::ipc::cmd_val_expr!(message, $cmd, $arg),)*);
            $crate::ipc::ipc_body(v)
        })();
        $crate::ipc::respond_sync_boxed(resolver, out);
        return true;
    }};
}

macro_rules! cmd_async_expr {
    ($msg:ident, $cmd:literal, s) => { $crate::ipc::cmd_state_arc(&$msg)? };
    ($msg:ident, $cmd:literal, a) => { $crate::ipc::cmd_app(&$msg) };
    ($msg:ident, $cmd:literal, w) => { $crate::ipc::cmd_win(&$msg)? };
    ($msg:ident, $cmd:literal, (jstr $k:literal)) => { $crate::ipc::cmd_str(&$msg, $k)? };
    ($msg:ident, $cmd:literal, (jostr $k:literal)) => { $crate::ipc::cmd_ostr(&$msg, $k)? };
    ($msg:ident, $cmd:literal, (jostr2 $k1:literal $k2:literal)) => { $crate::ipc::cmd_ostr_either(&$msg, $k1, $k2)? };
    ($msg:ident, $cmd:literal, (jbool $k:literal)) => { $crate::ipc::cmd_bool(&$msg, $k)? };
    ($msg:ident, $cmd:literal, (j $k:literal)) => { $crate::ipc::cmd_arg(&$msg, $k)? };
}

macro_rules! async_arm {
    ($invoke:ident, $cmd:literal, $policy:expr, $func:path $(, $arg:tt)*) => {{
        #[allow(unused_variables)]
        let tauri::ipc::Invoke { message, resolver, acl: _ } = $invoke;
        match (|| -> Result<_, tauri::ipc::InvokeError> {
            $crate::ipc::verify_ipc_window_acl(&message, $cmd, $policy)?;
            Ok($func($($crate::ipc::cmd_async_expr!(message, $cmd, $arg),)*))
        })() {
            Ok(fut) => $crate::ipc::respond_async_boxed(
                resolver,
                Box::pin(async move { $crate::ipc::ipc_finish(fut.await) }),
            ),
            Err(err) => $crate::ipc::respond_sync_boxed(resolver, Err(err)),
        }
        return true;
    }};
}

#[allow(unused_imports)]
pub(crate) use {async_arm, cmd_async_expr, cmd_val_expr, sync_arm};

pub(crate) fn invoke_handler(
) -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    move |invoke: tauri::ipc::Invoke<tauri::Wry>| -> bool {
        match invoke.message.command() {
            "get_app_state" => sync_arm!(invoke, "get_app_state", AllowWin::AnyAppWindow, val, commands::get_app_state, s),
            "toggle_workspace_readonly" => sync_arm!(invoke, "toggle_workspace_readonly", AllowWin::MainOnly, res, commands::toggle_workspace_readonly, a, s, (jbool "readOnly")),
            "release_kill_switch" => sync_arm!(invoke, "release_kill_switch", AllowWin::MainOrBall, val, commands::release_kill_switch, a, s),
            "save_settings" => sync_arm!(invoke, "save_settings", AllowWin::MainOrDash, res, commands::save_settings, a, s, (j "payload")),
            "start_oauth_pairing" => sync_arm!(invoke, "start_oauth_pairing", AllowWin::MainOnly, val, commands::start_oauth_pairing, s, (j "ttlSecs")),
            "revoke_oauth_client" => sync_arm!(invoke, "revoke_oauth_client", AllowWin::MainOnly, val, commands::revoke_oauth_client, s, (jstr "clientId")),
            "get_pending_approval" => sync_arm!(invoke, "get_pending_approval", AllowWin::ApproveOnly, val, commands::get_pending_approval, s),
            "clear_ball_custom_skin" => sync_arm!(invoke, "clear_ball_custom_skin", AllowWin::MainOnly, val, commands::clear_ball_custom_skin, a),
            "set_ball_custom_skin" => sync_arm!(invoke, "set_ball_custom_skin", AllowWin::MainOnly, res, commands::set_ball_custom_skin, a, (jstr "dataUrl")),
            "resolve_approval" => sync_arm!(invoke, "resolve_approval", AllowWin::ApproveOnly, res, commands::resolve_approval, a, s, (jstr "id"), (jbool "approved"), (jbool "rememberSession"), (jostr "editedCommand"), (j "trustWorkspace"), (jostr "allowSimilarPrefix"), (jostr "grantMode")),
            "set_workspace_trust" => sync_arm!(invoke, "set_workspace_trust", AllowWin::MainOnly, res, commands::set_workspace_trust, a, s, (jbool "trusted")),
            "set_workspace_full_auto" => sync_arm!(invoke, "set_workspace_full_auto", AllowWin::MainOnly, res, commands::set_workspace_full_auto, a, s, (jbool "enabled"), (jostr "workspaceId")),
            "focus_approval_window" => sync_arm!(invoke, "focus_approval_window", AllowWin::MainOnly, val, commands::focus_approval_window, a, s),
            "undo_checkpoint" => async_arm!(invoke, "undo_checkpoint", AllowWin::MainOrDash, commands::undo_checkpoint, s, (jostr "checkpointId"), (j "recentMinutes")),
            "set_ball_stealth_options" => sync_arm!(invoke, "set_ball_stealth_options", AllowWin::MainOnly, res, commands::set_ball_stealth_options, a, s, (j "stealth")),
            "begin_ball_drag" => sync_arm!(invoke, "begin_ball_drag", AllowWin::BallOnly, res, commands::begin_ball_drag, a, s),
            "update_ball_drag" => sync_arm!(invoke, "update_ball_drag", AllowWin::BallOnly, res, commands::update_ball_drag, a, (j "dx"), (j "dy")),
            "end_ball_drag" => sync_arm!(invoke, "end_ball_drag", AllowWin::BallOnly, res, commands::end_ball_drag, a, s),
            "show_ball_context_menu" => sync_arm!(invoke, "show_ball_context_menu", AllowWin::BallOnly, res, commands::show_ball_context_menu, a, s),
            "remove_workspace_folder" => sync_arm!(invoke, "remove_workspace_folder", AllowWin::MainOnly, res, commands::remove_workspace_folder, a, s, (j "path")),
            "open_path_in_explorer" => async_arm!(invoke, "open_path_in_explorer", AllowWin::MainOnly, commands::open_path_in_explorer, a, s, (jstr "target")),
            "reset_mcp_token" => sync_arm!(invoke, "reset_mcp_token", AllowWin::MainOnly, res, commands::reset_mcp_token, a, s),
            "get_recent_logs" => sync_arm!(invoke, "get_recent_logs", AllowWin::MainOnly, val, commands::get_recent_logs, s),
            "get_autostart" => sync_arm!(invoke, "get_autostart", AllowWin::MainOnly, val, commands::get_autostart, a),
            "set_autostart" => sync_arm!(invoke, "set_autostart", AllowWin::MainOnly, res, commands::set_autostart, a, (jbool "enabled")),
            "get_token_stats" => sync_arm!(invoke, "get_token_stats", AllowWin::MainOrBall, val, commands::get_token_stats, s),
            "get_workspace_rules" => sync_arm!(invoke, "get_workspace_rules", AllowWin::MainOnly, res, commands::get_workspace_rules, s),
            "save_workspace_rules" => sync_arm!(invoke, "save_workspace_rules", AllowWin::MainOnly, res, commands::save_workspace_rules, s, (jstr "ignore_text"), (jstr "rules_text")),
            "quit_app" => sync_arm!(invoke, "quit_app", AllowWin::MainOnly, val, commands::quit_app, a),
            "get_monitor_snapshot" => sync_arm!(invoke, "get_monitor_snapshot", AllowWin::AnyNonApprove, val, commands::get_monitor_snapshot, s),
            "list_custom_api_plans" => sync_arm!(invoke, "list_custom_api_plans", AllowWin::MainOrDash, val, commands::list_custom_api_plans, s),
            "set_window_behavior" => sync_arm!(invoke, "set_window_behavior", AllowWin::MainOnly, res, commands::set_window_behavior, a, s, (j "behavior")),
            "update_appearance" => sync_arm!(invoke, "update_appearance", AllowWin::MainOrDash, res, commands::update_appearance, a, s, (j "appearance")),
            "update_monitor_config" => sync_arm!(invoke, "update_monitor_config", AllowWin::MainOrDash, res, commands::update_monitor_config, a, s, (j "patch")),
            "set_toggle_shortcut" => sync_arm!(invoke, "set_toggle_shortcut", AllowWin::MainOnly, res, commands::set_toggle_shortcut, a, s, (jstr "shortcut")),
            "set_edge_dock" => sync_arm!(invoke, "set_edge_dock", AllowWin::MainOnly, res, commands::set_edge_dock, a, s, (jbool "enabled"), (jostr "side")),
            "set_auto_reconnect_tunnel" => sync_arm!(invoke, "set_auto_reconnect_tunnel", AllowWin::MainOnly, res, commands::set_auto_reconnect_tunnel, s, (jbool "enabled")),
            "open_dashboard_window" => sync_arm!(invoke, "open_dashboard_window", AllowWin::MainOrBallOrDock, res, commands::open_dashboard_window, a, (jostr "initialTab"), (jostr "modelHint")),
            "close_dashboard_window" => sync_arm!(invoke, "close_dashboard_window", AllowWin::DashOnly, res, commands::close_dashboard_window, a),
            "list_fingerprint_baselines" => async_arm!(invoke, "list_fingerprint_baselines", AllowWin::DashOnly, commands::list_fingerprint_baselines, s),
            "save_fingerprint_baseline" => async_arm!(invoke, "save_fingerprint_baseline", AllowWin::DashOnly, commands::save_fingerprint_baseline, s, (jstr "name"), (j "report")),
            "delete_fingerprint_baseline" => async_arm!(invoke, "delete_fingerprint_baseline", AllowWin::DashOnly, commands::delete_fingerprint_baseline, s, (jstr "baselineId")),
            "list_saved_relays" => sync_arm!(invoke, "list_saved_relays", AllowWin::DashOnly, val, commands::list_saved_relays, s),
            "save_relay_station" => sync_arm!(invoke, "save_relay_station", AllowWin::DashOnly, res, commands::save_relay_station, s, (jostr "id"), (jstr "name"), (jostr "protocol"), (jstr "baseUrl"), (jostr "apiKey"), (jostr "defaultModel")),
            "delete_saved_relay" => sync_arm!(invoke, "delete_saved_relay", AllowWin::DashOnly, res, commands::delete_saved_relay, s, (jstr "id")),
            "record_saved_relay_result" => sync_arm!(invoke, "record_saved_relay_result", AllowWin::DashOnly, res, commands::record_saved_relay_result, s, (jstr "id"), (jstr "verdict"), (j "score"), (jstr "model")),
            "rollback_session" => async_arm!(invoke, "rollback_session", AllowWin::MainOrDash, commands::rollback_session, s, (j "checkpointIds")),
            "get_bridge_quiz_prompt" => sync_arm!(invoke, "get_bridge_quiz_prompt", AllowWin::DashOnly, val, commands::get_bridge_quiz_prompt, s, (jostr "targetName")),
            "get_ball_menu_state" => sync_arm!(invoke, "get_ball_menu_state", AllowWin::BallMenuOnly, val, commands::get_ball_menu_state, s),
            "run_ball_menu_action" => sync_arm!(invoke, "run_ball_menu_action", AllowWin::BallOrMenu, res, commands::run_ball_menu_action, a, s, (jstr "action")),
            "save_hub_services" => sync_arm!(invoke, "save_hub_services", AllowWin::MainOnly, res, commands::save_hub_services, s, (j "services")),
            "generate_qr_svg_cmd" => sync_arm!(invoke, "generate_qr_svg_cmd", AllowWin::MainOrBallMenu, res, commands::generate_qr_svg_cmd, (jstr "content")),
            "copy_text_clipboard" => sync_arm!(invoke, "copy_text_clipboard", AllowWin::MainOrDashOrBallMenu, res, commands::copy_text_clipboard, (jstr "text")),
            "open_external_url" => async_arm!(invoke, "open_external_url", AllowWin::MainOnly, commands::open_external_url, a, (jstr "url")),
            "list_recent_checkpoints" => sync_arm!(invoke, "list_recent_checkpoints", AllowWin::MainOnly, val, commands::list_recent_checkpoints, s, (j "limit")),
            "copy_portable_to_desktop_cmd" => async_arm!(invoke, "copy_portable_to_desktop_cmd", AllowWin::MainOnly, commands::copy_portable_to_desktop_cmd, s),
            "export_redacted_diagnostics_cmd" => async_arm!(invoke, "export_redacted_diagnostics_cmd", AllowWin::MainOnly, commands::export_redacted_diagnostics_cmd, s, (jostr "netDiagNote")),
            "get_remote_config_state" => sync_arm!(invoke, "get_remote_config_state", AllowWin::MainOnly, val, commands::get_remote_config_state, s),
            "get_update_status" => sync_arm!(invoke, "get_update_status", AllowWin::MainOnly, val, commands::get_update_status, s),
            "get_background_image" => sync_arm!(invoke, "get_background_image", AllowWin::MainOrDash, res, commands::get_background_image, s),
            "set_background_image" => sync_arm!(invoke, "set_background_image", AllowWin::MainOnly, res, commands::set_background_image, a, s, (jostr "dataUrl")),
            "revoke_command_prefix" => sync_arm!(invoke, "revoke_command_prefix", AllowWin::MainOnly, res, commands::revoke_command_prefix, a, s, (jstr "workspaceId"), (jstr "prefix")),
            "show_main_panel" => sync_arm!(invoke, "show_main_panel", AllowWin::EdgeDockOnly, val, commands::show_main_panel, a),
            "get_gemini_bridge_status" => sync_arm!(invoke, "get_gemini_bridge_status", AllowWin::MainOnly, val, commands::get_gemini_bridge_status, s),
            "issue_gemini_path_token" => sync_arm!(invoke, "issue_gemini_path_token", AllowWin::MainOnly, res, commands::issue_gemini_path_token, s),
            "revoke_gemini_path_token" => sync_arm!(invoke, "revoke_gemini_path_token", AllowWin::MainOnly, val, commands::revoke_gemini_path_token, s),
            "register_gemini_extension_host" => sync_arm!(invoke, "register_gemini_extension_host", AllowWin::MainOnly, res, commands::register_gemini_extension_host, (jstr "browser"), (jstr "extensionId")),
            "open_gemini_extension_folder" => async_arm!(invoke, "open_gemini_extension_folder", AllowWin::MainOnly, commands::open_gemini_extension_folder),
            "list_owner_notes" => sync_arm!(invoke, "list_owner_notes", AllowWin::MainOnly, val, commands::list_owner_notes, s),
            "cancel_owner_note" => sync_arm!(invoke, "cancel_owner_note", AllowWin::MainOnly, val, commands::cancel_owner_note, s, (jstr "id")),
            "enqueue_owner_note" => sync_arm!(invoke, "enqueue_owner_note", AllowWin::MainOnly, res, commands::enqueue_owner_note, s, (jostr "clientTag"), (jstr "message"), (jostr "mode")),
            "dismiss_last_crash_cmd" => sync_arm!(invoke, "dismiss_last_crash_cmd", AllowWin::MainOnly, res, commands::dismiss_last_crash_cmd, w, s),
            #[cfg(all(windows, feature = "fusion-p1"))] "cage_candidate" => sync_arm!(invoke, "cage_candidate", AllowWin::DashOnly, res, commands::cage_candidate, w),
            "switch_workspace" => async_arm!(invoke, "switch_workspace", AllowWin::MainOnly, commands::switch_workspace, a, s, (jstr "newRoot"), (jbool "terminateOldJobs")),
            "trigger_kill_switch" => async_arm!(invoke, "trigger_kill_switch", AllowWin::MainOrBall, commands::trigger_kill_switch, a, s),
            "start_tunnel" => async_arm!(invoke, "start_tunnel", AllowWin::MainOnly, commands::start_tunnel, a, s, (j "kind")),
            "stop_tunnel" => async_arm!(invoke, "stop_tunnel", AllowWin::MainOnly, commands::stop_tunnel, a, s),
            "run_net_diag" => async_arm!(invoke, "run_net_diag", AllowWin::MainOnly, commands::run_net_diag, s),
            "pick_shortcut_target" => async_arm!(invoke, "pick_shortcut_target", AllowWin::MainOnly, commands::pick_shortcut_target, a, (jstr "mode")),
            "expand_ball_window" => async_arm!(invoke, "expand_ball_window", AllowWin::BallOnly, commands::expand_ball_window, a, s, (jbool "expanded"), (j "togglePanel")),
            "add_workspace_folder" => async_arm!(invoke, "add_workspace_folder", AllowWin::MainOnly, commands::add_workspace_folder, a, s),
            "workspace_checks" => async_arm!(invoke, "workspace_checks", AllowWin::MainOnly, commands::workspace_checks, s),
            "pick_workspace_folder" => async_arm!(invoke, "pick_workspace_folder", AllowWin::MainOnly, commands::pick_workspace_folder, a, s),
            "apply_legacy_import" => async_arm!(invoke, "apply_legacy_import", AllowWin::MainOnly, commands::apply_legacy_import, a, s, (jostr "legacyPath")),
            "refresh_monitor_usage" => async_arm!(invoke, "refresh_monitor_usage", AllowWin::MainOrDash, commands::refresh_monitor_usage, a, s, (j "force")),
            "clear_tokscale_cache" => async_arm!(invoke, "clear_tokscale_cache", AllowWin::MainOrDash, commands::clear_tokscale_cache, a, s),
            "set_monitor_fast_scan_mode" => async_arm!(invoke, "set_monitor_fast_scan_mode", AllowWin::MainOrDash, commands::set_monitor_fast_scan_mode, a, s, (jbool "enabled")),
            "mute_limit_provider" => async_arm!(invoke, "mute_limit_provider", AllowWin::MainOrDash, commands::mute_limit_provider, a, s, (jstr "providerId"), (jbool "muted")),
            "refresh_limits" => async_arm!(invoke, "refresh_limits", AllowWin::MainOrDash, commands::refresh_limits, a, s, (jostr "providerId")),
            "set_limit_credential" => async_arm!(invoke, "set_limit_credential", AllowWin::MainOnly, commands::set_limit_credential, a, s, (jstr "providerId"), (jstr "secret"), (jostr "baseUrl")),
            "save_custom_api_plan" => async_arm!(invoke, "save_custom_api_plan", AllowWin::MainOnly, commands::save_custom_api_plan, a, s, (j "plan"), (jostr "secret"), (j "clearSecret"), (jostr "curlText")),
            "delete_custom_api_plan" => async_arm!(invoke, "delete_custom_api_plan", AllowWin::MainOnly, commands::delete_custom_api_plan, a, s, (jstr "planId"), (jostr "source"), (jostr2 "bindingId" "binding_id")),
            "test_custom_api_plan" => async_arm!(invoke, "test_custom_api_plan", AllowWin::MainOnly, commands::test_custom_api_plan, s, (j "plan"), (jostr "secret"), (jostr "curlText")),
            "discover_fingerprint_endpoints" => async_arm!(invoke, "discover_fingerprint_endpoints", AllowWin::DashOnly, commands::discover_fingerprint_endpoints),
            "list_fingerprint_models" => async_arm!(invoke, "list_fingerprint_models", AllowWin::DashOnly, commands::list_fingerprint_models, s, (j "request")),
            "run_model_fingerprint" => async_arm!(invoke, "run_model_fingerprint", AllowWin::DashOnly, commands::run_model_fingerprint, s, (j "request")),
            "run_model_speed_test" => async_arm!(invoke, "run_model_speed_test", AllowWin::DashOnly, commands::run_model_speed_test, s, (j "req")),
            "check_fingerprint_endpoints_health" => async_arm!(invoke, "check_fingerprint_endpoints_health", AllowWin::DashOnly, commands::check_fingerprint_endpoints_health, s, (j "force")),
            "get_activity_sessions" => async_arm!(invoke, "get_activity_sessions", AllowWin::MainOrDash, commands::get_activity_sessions, s, (j "limit")),
            "export_usage_report" => async_arm!(invoke, "export_usage_report", AllowWin::MainOrDash, commands::export_usage_report, a, s, (jstr "format"), (j "period")),
            "get_bridge_peers" => async_arm!(invoke, "get_bridge_peers", AllowWin::DashOnly, commands::get_bridge_peers, s),
            "evaluate_bridge_quiz" => async_arm!(invoke, "evaluate_bridge_quiz", AllowWin::DashOnly, commands::evaluate_bridge_quiz, a, s, (jstr "peerName"), (jstr "rawAnswer")),
            "list_bridge_quiz_reports" => async_arm!(invoke, "list_bridge_quiz_reports", AllowWin::DashOnly, commands::list_bridge_quiz_reports, s),
            "get_hub_snapshot" => async_arm!(invoke, "get_hub_snapshot", AllowWin::MainOrBallMenu, commands::get_hub_snapshot, s, (j "force")),
            "hub_service_action" => async_arm!(invoke, "hub_service_action", AllowWin::MainOnly, commands::hub_service_action, a, s, (jstr "serviceId"), (jstr "action")),
            "hub_helper_action" => async_arm!(invoke, "hub_helper_action", AllowWin::MainOnly, commands::hub_helper_action, a, s, (jstr "action")),
            "hub_adb_connect" => async_arm!(invoke, "hub_adb_connect", AllowWin::MainOnly, commands::hub_adb_connect, s, (jstr "addr"), (jostr "pairCode")),
            "hub_adb_usb_to_wireless" => async_arm!(invoke, "hub_adb_usb_to_wireless", AllowWin::MainOnly, commands::hub_adb_usb_to_wireless, s),
            "hub_start_lan_gate" => async_arm!(invoke, "hub_start_lan_gate", AllowWin::MainOnly, commands::hub_start_lan_gate, s, (jstr "serviceId")),
            "hub_stop_lan_gate" => async_arm!(invoke, "hub_stop_lan_gate", AllowWin::MainOnly, commands::hub_stop_lan_gate, s, (jstr "serviceId")),
            "hub_probe_url" => async_arm!(invoke, "hub_probe_url", AllowWin::MainOnly, commands::hub_probe_url, s, (jstr "url")),
            "hub_one_click_connect" => async_arm!(invoke, "hub_one_click_connect", AllowWin::MainOrBallMenu, commands::hub_one_click_connect, s, (jstr "serviceId"), (j "preferPublic")),
            "check_app_update_cmd" => async_arm!(invoke, "check_app_update_cmd", AllowWin::MainOnly, commands::check_app_update_cmd, a, s),
            "check_app_update" => async_arm!(invoke, "check_app_update", AllowWin::MainOnly, commands::check_app_update, a, s, (j "manual")),
            "apply_app_update" => async_arm!(invoke, "apply_app_update", AllowWin::MainOnly, commands::apply_app_update, a, s),
            "refresh_remote_config" => async_arm!(invoke, "refresh_remote_config", AllowWin::MainOnly, commands::refresh_remote_config, a, s),
            "get_away_readiness_env" => async_arm!(invoke, "get_away_readiness_env", AllowWin::MainOnly, commands::get_away_readiness_env, s),
            "get_pinky_status" => async_arm!(invoke, "get_pinky_status", AllowWin::MainOnly, commands::get_pinky_status, s),
            "set_pinky_bridge_enabled" => async_arm!(invoke, "set_pinky_bridge_enabled", AllowWin::MainOnly, commands::set_pinky_bridge_enabled, s, (jbool "enabled")),
            "save_pinky_agent_token" => async_arm!(invoke, "save_pinky_agent_token", AllowWin::MainOnly, commands::save_pinky_agent_token, s, (jstr "token")),
            "launch_pinky_app" => async_arm!(invoke, "launch_pinky_app", AllowWin::MainOnly, commands::launch_pinky_app),
            "get_engine_versions_cmd" => async_arm!(invoke, "get_engine_versions_cmd", AllowWin::MainOnly, commands::get_engine_versions_cmd, w, s),
            "upgrade_engine_binary_cmd" => async_arm!(invoke, "upgrade_engine_binary_cmd", AllowWin::MainOnly, commands::upgrade_engine_binary_cmd, w, s, (jstr "engineId")),
            "export_diagnostic_bundle_cmd" => async_arm!(invoke, "export_diagnostic_bundle_cmd", AllowWin::MainOnly, commands::export_diagnostic_bundle_cmd, w, s, (jostr "netDiagNote")),
            "list_delegate_tasks" => sync_arm!(invoke, "list_delegate_tasks", AllowWin::MainOrDash, val, commands::list_delegate_tasks, s),
            "cancel_delegate_task" => sync_arm!(invoke, "cancel_delegate_task", AllowWin::MainOrDash, res, commands::cancel_delegate_task, s, (jstr "taskId")),
            "reset_delegate_circuit" => sync_arm!(invoke, "reset_delegate_circuit", AllowWin::MainOrDash, val, commands::reset_delegate_circuit, s),
            "list_worktree_sandboxes" => async_arm!(invoke, "list_worktree_sandboxes", AllowWin::MainOrDash, commands::list_worktree_sandboxes, s),
            "preview_worktree_merge" => async_arm!(invoke, "preview_worktree_merge", AllowWin::MainOrDash, commands::preview_worktree_merge, s, (jstr "sandboxId")),
            "apply_worktree_merge" => async_arm!(invoke, "apply_worktree_merge", AllowWin::MainOnly, commands::apply_worktree_merge, s, (jstr "sandboxId"), (jstr "confirmationId")),
            "discard_worktree_sandbox" => async_arm!(invoke, "discard_worktree_sandbox", AllowWin::MainOnly, commands::discard_worktree_sandbox, s, (jstr "sandboxId")),
            // ── v2.6.0 规则与提示词中心（#[cfg(feature = "agent-rules")]，17 命令；被裁剪时无业务桩） ──
            #[cfg(feature = "agent-rules")]
            "open_dashboard_rules" => sync_arm!(invoke, "open_dashboard_rules", AllowWin::MainOnly, res, commands::open_dashboard_rules, a, w, s, (jostr "instance_id"), (jostr "target_id")),
            #[cfg(feature = "agent-rules")]
            "consume_dashboard_rules_nav" => sync_arm!(invoke, "consume_dashboard_rules_nav", AllowWin::DashOnly, res, commands::consume_dashboard_rules_nav, w, s),
            #[cfg(feature = "agent-rules")]
            "agent_rules_get_state" => async_arm!(invoke, "agent_rules_get_state", AllowWin::DashOnly, commands::agent_rules_get_state, w, s),
            #[cfg(feature = "agent-rules")]
            "agent_rules_read_target" => async_arm!(invoke, "agent_rules_read_target", AllowWin::DashOnly, commands::agent_rules_read_target, w, s, (jstr "target_id")),
            #[cfg(feature = "agent-rules")]
            "agent_rules_register_custom_target" => async_arm!(invoke, "agent_rules_register_custom_target", AllowWin::DashOnly, commands::agent_rules_register_custom_target, w, s, (jstr "path"), (jostr "label"), (jostr "format_hint")),
            #[cfg(feature = "agent-rules")]
            "agent_rules_remove_custom_target" => sync_arm!(invoke, "agent_rules_remove_custom_target", AllowWin::DashOnly, res, commands::agent_rules_remove_custom_target, w, s, (jstr "target_id")),
            #[cfg(feature = "agent-rules")]
            "agent_rules_preview_plan" => async_arm!(invoke, "agent_rules_preview_plan", AllowWin::DashOnly, commands::agent_rules_preview_plan, w, s, (jstr "action"), (j "target_ids"), (jstr "draft_content"), (jostr "profile_id"), (j "repair_span")),
            #[cfg(feature = "agent-rules")]
            "agent_rules_commit_plan" => async_arm!(invoke, "agent_rules_commit_plan", AllowWin::DashOnly, commands::agent_rules_commit_plan, w, s, (jstr "plan_id")),
            #[cfg(feature = "agent-rules")]
            "agent_rules_recover_transaction" => async_arm!(invoke, "agent_rules_recover_transaction", AllowWin::DashOnly, commands::agent_rules_recover_transaction, w, s, (jstr "tx_id"), (jstr "action")),
            #[cfg(feature = "agent-rules")]
            "agent_rules_list_backups" => async_arm!(invoke, "agent_rules_list_backups", AllowWin::DashOnly, commands::agent_rules_list_backups, w, s, (jstr "target_id")),
            #[cfg(feature = "agent-rules")]
            "agent_rules_preview_restore" => async_arm!(invoke, "agent_rules_preview_restore", AllowWin::DashOnly, commands::agent_rules_preview_restore, w, s, (jstr "target_id"), (jstr "backup_id")),
            #[cfg(feature = "agent-rules")]
            "agent_rules_preset_action" => async_arm!(invoke, "agent_rules_preset_action", AllowWin::DashOnly, commands::agent_rules_preset_action, w, s, (jstr "action"), (jostr "dir_path"), (jostr "dir_id"), (jostr "file_path"), (jostr "preset_id"), (jostr "name"), (jostr "content"), (j "page"), (j "page_size")),
            #[cfg(feature = "agent-rules")]
            "agent_rules_scan_workspace" => async_arm!(invoke, "agent_rules_scan_workspace", AllowWin::DashOnly, commands::agent_rules_scan_workspace, w, s, (j "roots"), (j "max_depth"), (jstr "scan_id")),
            #[cfg(feature = "agent-rules")]
            "agent_rules_cancel_scan" => sync_arm!(invoke, "agent_rules_cancel_scan", AllowWin::DashOnly, res, commands::agent_rules_cancel_scan, w, s, (jstr "scan_id")),
            #[cfg(feature = "agent-rules")]
            "agent_rules_draft_sync" => sync_arm!(invoke, "agent_rules_draft_sync", AllowWin::DashOnly, res, commands::agent_rules_draft_sync, w, s, (jstr "session_id"), (jstr "target_key"), (j "version"), (jstr "content"), (jbool "dirty"), (jbool "ime_composing"), (j "persist_enabled")),
            #[cfg(feature = "agent-rules")]
            "agent_rules_draft_close_ack" => sync_arm!(invoke, "agent_rules_draft_close_ack", AllowWin::DashOnly, res, commands::agent_rules_draft_close_ack, a, w, s, (jstr "close_req_id"), (jstr "session_id"), (j "ack_version"), (jbool "allow_hide"), (jostr "reason")),
            #[cfg(feature = "agent-rules")]
            "agent_rules_draft_clear" => sync_arm!(invoke, "agent_rules_draft_clear", AllowWin::DashOnly, res, commands::agent_rules_draft_clear, w, s, (jstr "session_id"), (j "version")),
            // ── v2.6.0 客户端多开管理器（#[cfg(feature = "multi-instance")]，13 命令；被裁剪时无业务桩） ──
            #[cfg(feature = "multi-instance")]
            "multi_instance_list_summary" => async_arm!(invoke, "multi_instance_list_summary", AllowWin::MainOrDash, commands::multi_instance_list_summary, w, s),
            #[cfg(feature = "multi-instance")]
            "multi_instance_catalog" => async_arm!(invoke, "multi_instance_catalog", AllowWin::MainOnly, commands::multi_instance_catalog, w, s),
            #[cfg(feature = "multi-instance")]
            "multi_instance_list" => async_arm!(invoke, "multi_instance_list", AllowWin::MainOnly, commands::multi_instance_list, w, s),
            #[cfg(feature = "multi-instance")]
            "multi_instance_preflight" => async_arm!(invoke, "multi_instance_preflight", AllowWin::MainOnly, commands::multi_instance_preflight, w, s, (jstr "adapter_id"), (jstr "name"), (jstr "root_dir"), (jostr "binary_path"), (j "custom_args"), (j "custom_env")),
            #[cfg(feature = "multi-instance")]
            "multi_instance_create" => async_arm!(invoke, "multi_instance_create", AllowWin::MainOnly, commands::multi_instance_create, w, s, (jstr "adapter_id"), (jstr "name"), (jstr "root_dir"), (jostr "binary_path"), (j "custom_args"), (j "custom_env"), (jbool "create_shortcut")),
            #[cfg(feature = "multi-instance")]
            "multi_instance_update" => async_arm!(invoke, "multi_instance_update", AllowWin::MainOnly, commands::multi_instance_update, w, s, (jstr "instance_id"), (j "action"), (jostr "name"), (jostr "binary_path"), (jostr "root_dir")),
            #[cfg(feature = "multi-instance")]
            "multi_instance_launch" => async_arm!(invoke, "multi_instance_launch", AllowWin::MainOnly, commands::multi_instance_launch, w, s, (jstr "instance_id"), (jostr "workspace_dir")),
            #[cfg(feature = "multi-instance")]
            "multi_instance_health_check" => async_arm!(invoke, "multi_instance_health_check", AllowWin::MainOnly, commands::multi_instance_health_check, w, s, (jostr "instance_id")),
            #[cfg(feature = "multi-instance")]
            "multi_instance_shortcut_action" => async_arm!(invoke, "multi_instance_shortcut_action", AllowWin::MainOnly, commands::multi_instance_shortcut_action, w, s, (jstr "instance_id"), (j "action")),
            #[cfg(feature = "multi-instance")]
            "multi_instance_remove" => async_arm!(invoke, "multi_instance_remove", AllowWin::MainOnly, commands::multi_instance_remove, w, s, (jstr "instance_id"), (jbool "move_data_to_trash")),
            #[cfg(feature = "multi-instance")]
            "multi_instance_zcode_repair_preview" => async_arm!(invoke, "multi_instance_zcode_repair_preview", AllowWin::MainOnly, commands::multi_instance_zcode_repair_preview, w, s, (jostr "instance_id")),
            #[cfg(feature = "multi-instance")]
            "multi_instance_zcode_repair_apply" => async_arm!(invoke, "multi_instance_zcode_repair_apply", AllowWin::MainOnly, commands::multi_instance_zcode_repair_apply, w, s, (jstr "repair_plan_id")),
            #[cfg(feature = "multi-instance")]
            "multi_instance_zcode_repair_restore" => async_arm!(invoke, "multi_instance_zcode_repair_restore", AllowWin::MainOnly, commands::multi_instance_zcode_repair_restore, w, s, (jstr "backup_id")),
            #[cfg(all(windows, feature = "fusion-p1"))] "cage_status_once" => async_arm!(invoke, "cage_status_once", AllowWin::DashOnly, commands::cage_status_once, w, s),
            _ => crate::ext::dispatch_ipc(invoke),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{is_ball_opacity_only_settings_payload, is_ipc_request_allowed, is_window_allowed, AllowWin};
    use std::collections::HashMap;

    fn parse_policy(token: &str) -> AllowWin {
        match token.trim() {
            "AllowWin::MainOnly" => AllowWin::MainOnly,
            "AllowWin::DashOnly" => AllowWin::DashOnly,
            "AllowWin::MainOrDash" => AllowWin::MainOrDash,
            "AllowWin::ApproveOnly" => AllowWin::ApproveOnly,
            "AllowWin::BallOnly" => AllowWin::BallOnly,
            "AllowWin::BallMenuOnly" => AllowWin::BallMenuOnly,
            "AllowWin::BallOrMenu" => AllowWin::BallOrMenu,
            "AllowWin::EdgeDockOnly" => AllowWin::EdgeDockOnly,
            "AllowWin::MainOrBall" => AllowWin::MainOrBall,
            "AllowWin::MainOrBallMenu" => AllowWin::MainOrBallMenu,
            "AllowWin::MainOrDashOrBallMenu" => AllowWin::MainOrDashOrBallMenu,
            "AllowWin::MainOrBallOrDock" => AllowWin::MainOrBallOrDock,
            "AllowWin::AnyNonApprove" => AllowWin::AnyNonApprove,
            "AllowWin::AnyAppWindow" => AllowWin::AnyAppWindow,
            other => panic!("unexpected AllowWin token in ipc.rs: {}", other),
        }
    }

    fn declared_dispatch_policies() -> HashMap<String, AllowWin> {
        let sources = [include_str!("ipc.rs"), include_str!("ext/real/ipc.rs")];
        let mut map = HashMap::new();
        for src in sources {
            for line in src.lines() {
                let trimmed = line.trim();
                let arm_body = if let Some(idx) = trimmed.find("sync_arm!(invoke, \"") {
                    &trimmed[idx + "sync_arm!(invoke, \"".len()..]
                } else if let Some(idx) = trimmed.find("async_arm!(invoke, \"") {
                    &trimmed[idx + "async_arm!(invoke, \"".len()..]
                } else {
                    continue;
                };
                let Some((cmd, rest)) = arm_body.split_once('"') else {
                    continue;
                };
                let rest = rest.trim_start().trim_start_matches(',').trim_start();
                let policy_tok = rest.split(',').next().expect("policy token after command name");
                let prev = map.insert(cmd.to_string(), parse_policy(policy_tok));
                assert!(prev.is_none(), "duplicate IPC arm for command '{}'", cmd);
            }
        }
        map
    }

    #[test]
    fn dispatch_table_attaches_explicit_window_policy_to_all_186_commands() {
        let policies = declared_dispatch_policies();
        assert_eq!(policies.len(), 186, "expected exactly 186 IPC commands with ACL policies");
    }

    #[test]
    fn low_privilege_windows_are_rejected_on_high_risk_and_approval_commands() {
        let policies = declared_dispatch_policies();
        let low_priv_windows = ["ball", "edge-dock", "ball-menu"];
        let restricted_cmds = [
            "reset_mcp_token",
            "resolve_approval",
            "set_workspace_full_auto",
            "toggle_workspace_readonly",
            "set_workspace_trust",
            "save_workspace_rules",
            "env_shield_open_slot_capsule",
            "env_shield_save_node_or_chain",
            "env_shield_snapshot",
            "env_shield_run_check",
            "webquota_rotate_key",
            "webquota_enable",
            "webquota_set_remote",
            "client_commit",
            "wq_apply",
            "revoke_oauth_client",
            "issue_gemini_path_token",
            "switch_workspace",
            "save_settings",
            "save_custom_api_plan",
            "delete_custom_api_plan",
            "test_custom_api_plan",
            "check_app_update",
            "apply_app_update",
            "get_update_status",
            "list_delegate_tasks",
            "cancel_delegate_task",
            "reset_delegate_circuit",
            "list_worktree_sandboxes",
            "preview_worktree_merge",
            "apply_worktree_merge",
            "discard_worktree_sandbox",
        ];

        for cmd in restricted_cmds {
            let policy = *policies
                .get(cmd)
                .unwrap_or_else(|| panic!("missing policy for {}", cmd));
            for win in low_priv_windows {
                assert!(
                    !is_window_allowed(win, policy),
                    "low-privilege window '{}' must be rejected by AllowWin policy for '{}'",
                    win,
                    cmd
                );
                assert!(
                    !is_ipc_request_allowed(win, cmd, policy, None),
                    "low-privilege window '{}' must be rejected on '{}'",
                    win,
                    cmd
                );
            }
            // Unknown / spoofed window labels are always rejected.
            assert!(!is_window_allowed("untrusted", policy));
            assert!(!is_window_allowed("", policy));
        }

        // `approve` window must also be rejected on all admin/security write commands.
        for cmd in [
            "reset_mcp_token",
            "set_workspace_full_auto",
            "toggle_workspace_readonly",
            "set_workspace_trust",
            "save_settings",
            "save_workspace_rules",
            "env_shield_open_slot_capsule",
            "client_commit",
            "wq_apply",
            "revoke_oauth_client",
            "issue_gemini_path_token",
            "save_custom_api_plan",
            "delete_custom_api_plan",
            "test_custom_api_plan",
            "check_app_update",
            "apply_app_update",
            "get_update_status",
            "apply_worktree_merge",
            "discard_worktree_sandbox",
        ] {
            let policy = policies[cmd];
            assert!(
                !is_ipc_request_allowed("approve", cmd, policy, None),
                "approve window must not invoke '{}'",
                cmd
            );
        }

        // `resolve_approval` is strictly ApproveOnly (not even main or dashboard).
        let resolve_pol = policies["resolve_approval"];
        assert!(is_window_allowed("approve", resolve_pol));
        for other in ["main", "dashboard", "ball", "ball-menu", "edge-dock"] {
            assert!(
                !is_window_allowed(other, resolve_pol),
                "window '{}' must not invoke resolve_approval",
                other
            );
        }
    }

    #[test]
    fn save_settings_ball_opacity_narrow_exception_blocks_all_other_fields() {
        let policies = declared_dispatch_policies();
        let policy = policies["save_settings"];

        assert!(is_ipc_request_allowed("main", "save_settings", policy, None));
        assert!(is_ipc_request_allowed("dashboard", "save_settings", policy, None));

        let ok_payload = serde_json::json!({ "ball_opacity": 80 });
        assert!(is_ball_opacity_only_settings_payload(&ok_payload));
        assert!(is_ipc_request_allowed(
            "ball",
            "save_settings",
            policy,
            Some(&ok_payload)
        ));

        for bad_payload in [
            serde_json::json!({ "ball_opacity": 80, "auto_approve_normal_writes": true }),
            serde_json::json!({ "port": 9999 }),
            serde_json::json!({ "ngrok_authtoken": "secret" }),
            serde_json::json!({ "custom_tunnel_bin": "cmd.exe" }),
            serde_json::json!({ "ball_opacity": "80" }),
            serde_json::json!({}),
        ] {
            assert!(!is_ball_opacity_only_settings_payload(&bad_payload));
            assert!(
                !is_ipc_request_allowed("ball", "save_settings", policy, Some(&bad_payload)),
                "ball must be rejected on save_settings payload {}",
                bad_payload
            );
        }

        for other in ["ball-menu", "edge-dock", "approve"] {
            assert!(!is_ipc_request_allowed(
                other,
                "save_settings",
                policy,
                Some(&ok_payload)
            ));
        }
    }

    #[test]
    fn legitimate_window_callers_across_all_six_windows_are_allowed() {
        let policies = declared_dispatch_policies();
        let allowed_cases: &[(&str, &[&str])] = &[
            // 1. main (src/panel/)
            (
                "main",
                &[
                    "get_app_state",
                    "get_monitor_snapshot",
                    "reset_mcp_token",
                    "set_workspace_full_auto",
                    "toggle_workspace_readonly",
                    "set_workspace_trust",
                    "save_settings",
                    "save_workspace_rules",
                    "env_shield_open_slot_capsule",
                    "webquota_enable",
                    "webquota_refresh_real_quota",
                    "revoke_oauth_client",
                    "issue_gemini_path_token",
                    "trigger_kill_switch",
                    "release_kill_switch",
                    "open_dashboard_window",
                    "copy_text_clipboard",
                    "get_hub_snapshot",
                    "hub_one_click_connect",
                    "list_custom_api_plans",
                    "save_custom_api_plan",
                    "delete_custom_api_plan",
                    "test_custom_api_plan",
                    "check_app_update",
                    "apply_app_update",
                    "get_update_status",
                    "list_delegate_tasks",
                    "cancel_delegate_task",
                    "reset_delegate_circuit",
                    "list_worktree_sandboxes",
                    "preview_worktree_merge",
                    "apply_worktree_merge",
                    "discard_worktree_sandbox",
                ],
            ),
            // 2. dashboard (src/dashboard/)
            (
                "dashboard",
                &[
                    "get_app_state",
                    "get_monitor_snapshot",
                    "list_custom_api_plans",
                    "close_dashboard_window",
                    "run_model_fingerprint",
                    "wq_plan",
                    "wq_apply",
                    "cage_candidate",
                    "cage_status_once",
                    "save_settings",
                    "update_appearance",
                    "refresh_monitor_usage",
                    "webquota_refresh_real_quota",
                    "copy_text_clipboard",
                    "list_delegate_tasks",
                    "cancel_delegate_task",
                    "reset_delegate_circuit",
                    "list_worktree_sandboxes",
                    "preview_worktree_merge",
                ],
            ),
            // 3. ball (src/ball/)
            (
                "ball",
                &[
                    "get_app_state",
                    "get_monitor_snapshot",
                    "get_token_stats",
                    "begin_ball_drag",
                    "update_ball_drag",
                    "end_ball_drag",
                    "expand_ball_window",
                    "show_ball_context_menu",
                    "run_ball_menu_action",
                    "trigger_kill_switch",
                    "release_kill_switch",
                    "open_dashboard_window",
                ],
            ),
            // 4. ball-menu (src/ball-menu/)
            (
                "ball-menu",
                &[
                    "get_ball_menu_state",
                    "run_ball_menu_action",
                    "get_hub_snapshot",
                    "generate_qr_svg_cmd",
                    "hub_one_click_connect",
                    "copy_text_clipboard",
                ],
            ),
            // 5. edge-dock (src/edge-dock/)
            (
                "edge-dock",
                &[
                    "get_app_state",
                    "get_monitor_snapshot",
                    "show_main_panel",
                    "open_dashboard_window",
                ],
            ),
            // 6. approve (src/approve/)
            ("approve", &["get_app_state", "get_pending_approval", "resolve_approval"]),
        ];

        for &(win, cmds) in allowed_cases {
            for &cmd in cmds {
                let policy = *policies
                    .get(cmd)
                    .unwrap_or_else(|| panic!("missing policy for {}", cmd));
                assert!(
                    is_window_allowed(win, policy),
                    "legitimate window '{}' must be allowed for '{}'",
                    win,
                    cmd
                );
            }
        }

        // Destructive worktree merge/discard commands are MainOnly (dashboard must be rejected).
        for main_only_wt_cmd in ["apply_worktree_merge", "discard_worktree_sandbox"] {
            let policy = policies[main_only_wt_cmd];
            assert!(
                !is_window_allowed("dashboard", policy),
                "dashboard must not invoke MainOnly command '{}'",
                main_only_wt_cmd
            );
        }
    }

    #[test]
    fn v260_rules_and_multi_instance_acl_boundaries_are_enforced() {
        let policies = declared_dispatch_policies();
        let low_priv = ["ball", "ball-menu", "edge-dock", "approve", "untrusted", ""];

        let dash_only_rules = [
            "consume_dashboard_rules_nav",
            "agent_rules_get_state",
            "agent_rules_read_target",
            "agent_rules_register_custom_target",
            "agent_rules_remove_custom_target",
            "agent_rules_preview_plan",
            "agent_rules_commit_plan",
            "agent_rules_recover_transaction",
            "agent_rules_list_backups",
            "agent_rules_preview_restore",
            "agent_rules_preset_action",
            "agent_rules_scan_workspace",
            "agent_rules_cancel_scan",
            "agent_rules_draft_sync",
            "agent_rules_draft_close_ack",
            "agent_rules_draft_clear",
        ];
        for cmd in dash_only_rules {
            let pol = policies[cmd];
            assert_eq!(pol, AllowWin::DashOnly, "'{}' must be DashOnly", cmd);
            assert!(is_window_allowed("dashboard", pol));
            assert!(!is_window_allowed("main", pol), "main must be rejected on '{}'", cmd);
            for win in low_priv {
                assert!(!is_window_allowed(win, pol), "'{}' must be rejected on '{}'", win, cmd);
            }
        }

        let main_only_cmds = [
            "open_dashboard_rules",
            "multi_instance_catalog",
            "multi_instance_list",
            "multi_instance_preflight",
            "multi_instance_create",
            "multi_instance_update",
            "multi_instance_launch",
            "multi_instance_health_check",
            "multi_instance_shortcut_action",
            "multi_instance_remove",
            "multi_instance_zcode_repair_preview",
            "multi_instance_zcode_repair_apply",
            "multi_instance_zcode_repair_restore",
        ];
        for cmd in main_only_cmds {
            let pol = policies[cmd];
            assert_eq!(pol, AllowWin::MainOnly, "'{}' must be MainOnly", cmd);
            assert!(is_window_allowed("main", pol));
            assert!(!is_window_allowed("dashboard", pol), "dashboard must be rejected on '{}'", cmd);
            for win in low_priv {
                assert!(!is_window_allowed(win, pol), "'{}' must be rejected on '{}'", win, cmd);
            }
        }

        let summary_pol = policies["multi_instance_list_summary"];
        assert_eq!(summary_pol, AllowWin::MainOrDash);
        assert!(is_window_allowed("main", summary_pol));
        assert!(is_window_allowed("dashboard", summary_pol));
        for win in low_priv {
            assert!(!is_window_allowed(win, summary_pol));
        }
    }
}
