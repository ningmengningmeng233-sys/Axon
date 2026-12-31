//! 统一 Tauri 窗口标签与随包本地页面来源校验（零业务模块依赖）。

use axon_core::ipc_error::{FusionError, FusionErrorCode};

#[inline(never)]
pub fn verify_app_window_origin(
    label: &str,
    url_str: &str,
    is_dev: bool,
    allow_main: bool,
    denied_msg: &str,
    origin_err_code: FusionErrorCode,
) -> Result<(), FusionError> {
    let expected_paths: &[&str] = match label {
        "dashboard" => &["/dashboard.html"],
        "main" if allow_main => &["/index.html", "/"],
        _ => {
            return Err(FusionError::new(
                FusionErrorCode::Denied,
                denied_msg,
                false,
                if allow_main {
                    "open_panel_or_dashboard"
                } else {
                    "open_dashboard"
                },
            ));
        }
    };

    let parsed = reqwest::Url::parse(url_str.trim()).map_err(|_| {
        FusionError::new(
            origin_err_code,
            "调用来源 URL 无效，已拒绝执行",
            false,
            "reload_window",
        )
    })?;

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(FusionError::new(
            origin_err_code,
            "调用来源包含非预期认证信息，已拒绝执行",
            false,
            "reload_window",
        ));
    }

    let scheme = parsed.scheme();
    let host = parsed.host_str();
    let port = parsed.port();

    let bundled_prod = (scheme == "tauri" && host == Some("localhost") && port.is_none())
        || ((scheme == "http" || scheme == "https")
            && host == Some("tauri.localhost")
            && port.is_none());
    let dev_local = is_dev && scheme == "http" && host == Some("localhost") && port == Some(1420);

    if !bundled_prod && !dev_local {
        return Err(FusionError::new(
            origin_err_code,
            "拒绝来自非随包本地页面的敏感请求",
            false,
            "reload_window",
        ));
    }

    if !expected_paths.contains(&parsed.path()) {
        return Err(FusionError::new(
            origin_err_code,
            "当前页面路径与预期内置页面不匹配",
            false,
            "reload_window",
        ));
    }

    Ok(())
}

#[inline(never)]
pub fn verify_app_command_window(
    window: &tauri::WebviewWindow,
    allow_main: bool,
    denied_msg: &str,
    origin_err_code: FusionErrorCode,
) -> Result<(), FusionError> {
    let label = window.label();
    let url = window.url().map_err(|_| {
        FusionError::new(
            origin_err_code,
            "无法读取调用窗口来源地址，已拒绝执行",
            false,
            "reload_window",
        )
    })?;
    verify_app_window_origin(
        label,
        url.as_str(),
        cfg!(debug_assertions),
        allow_main,
        denied_msg,
        origin_err_code,
    )
}

#[inline(never)]
pub fn verify_main_only_window_origin(
    label: &str,
    url_str: &str,
    is_dev: bool,
    denied_msg: &str,
    origin_err_code: FusionErrorCode,
) -> Result<(), FusionError> {
    if label != "main" {
        return Err(FusionError::new(
            FusionErrorCode::Denied,
            denied_msg,
            false,
            "open_panel",
        ));
    }
    verify_app_window_origin(label, url_str, is_dev, true, denied_msg, origin_err_code)
}

#[inline(never)]
pub fn verify_main_only_window(
    window: &tauri::WebviewWindow,
    denied_msg: &str,
    origin_err_code: FusionErrorCode,
) -> Result<(), FusionError> {
    let label = window.label();
    let url = window.url().map_err(|_| {
        FusionError::new(
            origin_err_code,
            "无法读取调用窗口来源地址，已拒绝执行",
            false,
            "reload_window",
        )
    })?;
    verify_main_only_window_origin(
        label,
        url.as_str(),
        cfg!(debug_assertions),
        denied_msg,
        origin_err_code,
    )
}

#[cfg(test)]
mod tests {
    use super::{verify_app_window_origin, verify_main_only_window_origin};
    use axon_core::ipc_error::FusionErrorCode;

    #[test]
    fn main_only_origin_accepts_bundled_main_and_rejects_dashboard_and_external() {
        assert!(verify_main_only_window_origin(
            "main",
            "http://tauri.localhost/index.html",
            false,
            "denied",
            FusionErrorCode::Denied,
        )
        .is_ok());
        assert!(verify_main_only_window_origin(
            "main",
            "tauri://localhost/",
            false,
            "denied",
            FusionErrorCode::Denied,
        )
        .is_ok());
        assert!(verify_main_only_window_origin(
            "dashboard",
            "http://tauri.localhost/dashboard.html",
            false,
            "denied",
            FusionErrorCode::Denied,
        )
        .is_err());
        assert!(verify_main_only_window_origin(
            "main",
            "http://tauri.localhost/dashboard.html",
            false,
            "denied",
            FusionErrorCode::Denied,
        )
        .is_err());
        assert!(verify_main_only_window_origin(
            "main",
            "https://evil.example.com/index.html",
            false,
            "denied",
            FusionErrorCode::Denied,
        )
        .is_err());
        assert!(verify_main_only_window_origin(
            "ball",
            "http://tauri.localhost/ball.html",
            false,
            "denied",
            FusionErrorCode::Denied,
        )
        .is_err());
    }

    #[test]
    fn dash_only_origin_rejects_main_and_accepts_bundled_dashboard() {
        assert!(verify_app_window_origin(
            "dashboard",
            "http://tauri.localhost/dashboard.html",
            false,
            false,
            "denied",
            FusionErrorCode::Denied,
        )
        .is_ok());
        assert!(verify_app_window_origin(
            "main",
            "http://tauri.localhost/index.html",
            false,
            false,
            "denied",
            FusionErrorCode::Denied,
        )
        .is_err());
        assert!(verify_app_window_origin(
            "dashboard",
            "https://attacker.example/dashboard.html",
            false,
            false,
            "denied",
            FusionErrorCode::Denied,
        )
        .is_err());
    }
}
