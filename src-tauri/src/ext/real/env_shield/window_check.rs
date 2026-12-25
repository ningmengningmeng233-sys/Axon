/// Validates caller window label ∈ `{"dashboard", "main"}` and URL origin matches
/// the bundled local application page (`dashboard.html` / `index.html`).
/// Rejects `ball`, `edge-dock`, `ball-menu`, `approve` and any remote/HTTP origin with zero side effects.
pub fn verify_env_shield_window_label_and_url(
    label: &str,
    url_str: &str,
    is_dev: bool,
) -> Result<(), lingo_core::ipc_error::FusionError> {
    crate::security::window_origin::verify_app_window_origin(
        label,
        url_str,
        is_dev,
        true,
        "当前窗口无权访问可信环境与真实额度控制面",
        lingo_core::ipc_error::FusionErrorCode::Denied,
    )
}

pub fn verify_env_shield_command_window(
    window: &tauri::WebviewWindow,
) -> Result<(), lingo_core::ipc_error::FusionError> {
    crate::security::window_origin::verify_app_command_window(
        window,
        true,
        "当前窗口无权访问可信环境与真实额度控制面",
        lingo_core::ipc_error::FusionErrorCode::Denied,
    )
}
