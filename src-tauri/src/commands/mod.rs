use crate::state::AppRuntimeState;
use crate::AppError;
use std::sync::Arc;

pub(crate) mod app;
pub(crate) mod approval;
pub(crate) mod ball;
pub(crate) mod diagnostics;
#[cfg(feature = "private-ext")]
pub(crate) mod env_shield;
pub(crate) mod fingerprint;
pub(crate) mod gemini_bridge;
pub(crate) mod hub;
pub(crate) mod monitor;
pub(crate) mod relay;
pub(crate) mod tunnel;
#[cfg(feature = "private-ext")]
pub(crate) mod webquota;
pub(crate) mod workspace;

pub use app::*;
pub use approval::*;
pub use ball::*;
pub use diagnostics::*;
#[cfg(feature = "private-ext")]
pub use env_shield::*;
pub use fingerprint::*;
pub use gemini_bridge::*;
pub use hub::*;
pub use monitor::*;
pub use relay::*;
pub use tunnel::*;
#[cfg(feature = "private-ext")]
pub use webquota::*;
pub use workspace::*;

pub(crate) trait CmdStateExt {
    fn inner(&self) -> &Arc<AppRuntimeState>;
}
impl CmdStateExt for Arc<AppRuntimeState> {
    #[inline(always)]
    fn inner(&self) -> &Arc<AppRuntimeState> {
        self
    }
}

pub(crate) trait FromJoinError {
    fn from_join_error(err: tokio::task::JoinError) -> Self;
}

impl FromJoinError for AppError {
    fn from_join_error(err: tokio::task::JoinError) -> Self {
        AppError::Platform(format!("后台任务异常终止: {}", err))
    }
}

impl FromJoinError for lingo_core::ipc_error::FusionError {
    fn from_join_error(err: tokio::task::JoinError) -> Self {
        lingo_core::ipc_error::FusionError::new(
            lingo_core::ipc_error::FusionErrorCode::Unavailable,
            format!("后台任务异常终止: {}", err),
            true,
            "retry_later",
        )
    }
}

impl FromJoinError for String {
    fn from_join_error(err: tokio::task::JoinError) -> Self {
        format!("后台任务异常终止: {}", err)
    }
}

pub(crate) async fn spawn_blocking_ipc<T, E, F>(f: F) -> Result<T, E>
where
    T: Send + 'static,
    E: FromJoinError + Send + 'static,
    F: FnOnce() -> Result<T, E> + Send + 'static,
{
    match tokio::task::spawn_blocking(f).await {
        Ok(res) => res,
        Err(join_err) => Err(E::from_join_error(join_err)),
    }
}

pub(crate) fn validate_external_http_url(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(AppError::Config("只能打开有效的 http/https 网址".into()));
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| AppError::Config("只能打开有效的 http/https 网址".into()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(AppError::Config("只能打开 http/https 网址".into()));
    }
    if parsed.host_str().is_none() || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::Config(
            "网址格式不安全或包含登录凭据，已拒绝打开".into(),
        ));
    }
    Ok(parsed.to_string())
}

pub(crate) fn verify_env_shield_window_app_err(window: &tauri::WebviewWindow) -> Result<(), AppError> {
    crate::security::window_origin::verify_app_command_window(
        window,
        true,
        "当前窗口无权访问可信环境与真实额度控制面",
        lingo_core::ipc_error::FusionErrorCode::Denied,
    )
    .map_err(|e| AppError::Security(e.message))
}
