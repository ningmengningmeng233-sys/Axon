//! 公开版零开销空壳实现（与 `ext::real` 保持 100% 一致的内部签名，不包含任何私有名或私有实现）。

use crate::config::HubServiceProfile;
use crate::engines::EngineStatusItem;
use crate::hub::HubActionResult;
use crate::native_host::NativeControlBackend;
use crate::state::AppRuntimeState;
use crate::tunnel::TunnelState;
use crate::AppError;
use serde_json::{Map, Value};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::AppHandle;
use tokio::sync::watch;

#[cfg(any(test, all(not(debug_assertions), feature = "custom-protocol")))]
pub(crate) const IS_PRIVATE_EXT: bool = false;

#[inline]
pub(crate) fn dispatch_ipc(_invoke: tauri::ipc::Invoke<tauri::Wry>) -> bool {
    false
}

#[inline]
pub(crate) fn default_private_hub_services() -> Vec<HubServiceProfile> {
    Vec::new()
}

#[inline]
pub(crate) fn beginner_private_service_presets() -> Vec<HubServiceProfile> {
    Vec::new()
}

#[inline]
pub(crate) fn private_service_process_hints(_service_id: &str) -> &'static [&'static str] {
    &[]
}

#[inline]
pub(crate) fn detect_private_service_executable(
    _service_id: &str,
    _hints: &[&str],
    _desktop_dir: Option<&Path>,
    _doc_dir: Option<&Path>,
    _local_app_data: Option<&Path>,
    _program_files: &[&Path],
    _path_var: Option<&OsStr>,
) -> Option<PathBuf> {
    None
}

#[inline]
pub(crate) fn private_service_short_name(_service_id: &str) -> Option<&'static str> {
    None
}

#[inline]
pub(crate) fn private_remote_tool_aliases(_service_id: &str) -> &'static [&'static str] {
    &[]
}

#[inline]
pub(crate) fn is_private_hub_action(_action: &str) -> bool {
    false
}

#[inline]
pub(crate) fn try_run_private_hub_service_action(
    _action: &str,
    _workspace_dir: Option<&Path>,
) -> Option<Result<HubActionResult, AppError>> {
    None
}

#[inline]
pub(crate) fn try_handle_private_ball_action(_app: &AppHandle, _action: &str) -> bool {
    false
}

#[inline]
pub(crate) async fn collect_private_engines(
    _exe_dir: Option<&Path>,
    _data_dir: Option<&Path>,
) -> Vec<EngineStatusItem> {
    Vec::new()
}

#[inline]
pub(crate) async fn upgrade_private_engine(
    _engine_id: &str,
    _exe_dir: Option<&Path>,
    _data_dir: Option<&Path>,
    _proxy_url: Option<&str>,
) -> Option<Result<EngineStatusItem, AppError>> {
    None
}

#[inline]
pub(crate) fn setup_private_hooks(_app: &AppHandle, _state: &Arc<AppRuntimeState>) {}

#[inline]
pub(crate) fn spawn_private_autostart(
    _state: Arc<AppRuntimeState>,
    _stop_rx: watch::Receiver<bool>,
) {
}

#[inline]
pub(crate) async fn shutdown_private_pre_tunnel(_state: &Arc<AppRuntimeState>) {}

#[inline]
pub(crate) async fn shutdown_private_post_mcp(_state: &Arc<AppRuntimeState>) {}

#[inline]
pub(crate) fn set_webquota_cloudflare_only(_state: &AppRuntimeState, _cf_only: bool) {}

#[inline]
pub(crate) fn on_tunnel_lifecycle_update(_state: &AppRuntimeState, _ts: &TunnelState) {}

#[inline]
pub(crate) fn matches_private_commandcode_title(_title: &str) -> bool {
    false
}

#[inline]
pub(crate) fn is_private_native_op(_op: &str) -> bool {
    false
}

#[inline]
pub(crate) fn dispatch_private_native_op(
    _op: &str,
    _obj: &Map<String, Value>,
    _req: &Value,
    _backend: &dyn NativeControlBackend,
) -> Option<Value> {
    None
}

#[inline]
pub(crate) fn handle_private_native_op(
    _state: &Arc<AppRuntimeState>,
    _op: &str,
    _payload: Value,
) -> Result<Value, String> {
    Err("当前版本未启用该扩展功能".to_string())
}
