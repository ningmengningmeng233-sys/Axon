use crate::state::AppRuntimeState;
use crate::windows::request_graceful_exit;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager, RunEvent};
use tokio::sync::watch;

/// Broadcasts the unified shutdown signal to all background loops.
pub(super) fn broadcast_shutdown(stop_tx: &watch::Sender<bool>) {
    let _ = stop_tx.send(true);
}

pub(super) fn handle_run_event(
    app_handle: &AppHandle,
    event: RunEvent,
    stop_tx: &watch::Sender<bool>,
) {
    match event {
        RunEvent::ExitRequested { api, .. } => {
            broadcast_shutdown(stop_tx);
            let should_graceful = app_handle
                .try_state::<Arc<AppRuntimeState>>()
                .is_some_and(|st| !st.windows.is_shutdown_done());
            if should_graceful {
                api.prevent_exit();
                request_graceful_exit(app_handle);
            }
        }
        RunEvent::Exit => {
            broadcast_shutdown(stop_tx);
            crate::platform::set_keep_awake(false);
            if let Some(st_ref) = app_handle.try_state::<Arc<AppRuntimeState>>() {
                if !st_ref.windows.is_shutdown_done() {
                    let st = Arc::clone(st_ref.inner());
                    st.task_watchdog.stop();
                    st.approval_gate.trigger_kill_switch();
                    let _ = st.token_stats.flush_if_dirty();
                    let _ = st.jobs.kill_all_jobs();
                    tauri::async_runtime::block_on(async move {
                        let _ = tokio::time::timeout(Duration::from_secs(2), async move {
                            #[cfg(feature = "private-ext")]
                            st.env_shield.watchdog().stop().await;
                            let _ = st.tunnel_manager.stop(None).await;
                            if let Some(srv) = st.mcp_server.lock().await.take() {
                                srv.shutdown().await;
                            }
                            if let Some(nc) = st.native_control.lock().await.take() {
                                nc.shutdown().await;
                            }
                            #[cfg(feature = "private-ext")]
                            st.webquota.shutdown().await;
                        })
                        .await;
                    });
                }
                if let Err(err) = st_ref.flush_deferred_config() {
                    st_ref.log_vault.emit_log(
                        "WARN",
                        "config",
                        &format!("退出前刷新延迟配置失败: {}", err),
                    );
                }
            }
        }
        _ => {}
    }
}
