//! 对外全能力便携版（关闭 `personal-gateways` 时）的私人网关零开销空壳实现。
//!
//! 保留 WebQuota / EnvShield / 媒体清洗等完整产品能力，仅剥离个人私有网关名与本机路径探测。

use crate::config::HubServiceProfile;
use crate::hub::HubActionResult;
use crate::AppError;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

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
