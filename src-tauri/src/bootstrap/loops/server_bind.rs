use super::{is_stopped, sleep_or_stop, wait_for_stop};
use crate::config::TunnelKind;
use crate::native_backend::LingoNativeBackend;
use crate::native_host::NativeControlBackend;
use crate::state::AppRuntimeState;
use crate::tray::{start_tunnel_kind_async, trigger_tunnel_toggle_async};
use crate::windows::open_or_focus_main_panel;
use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tauri::AppHandle;
use tokio::sync::watch;

pub(in crate::bootstrap) struct ServerBindOptions {
    pub show_ball: bool,
    pub auto_connect: bool,
    pub auto_reconnect_tunnel: bool,
    pub last_active_tunnel_kind: Option<TunnelKind>,
    pub launched_via_autostart: bool,
}

#[cfg(feature = "private-ext")]
pub(super) fn spawn_webquota_autostart(
    state: Arc<AppRuntimeState>,
    stop_rx: watch::Receiver<bool>,
) {
    tauri::async_runtime::spawn(async move {
        if is_stopped(&stop_rx) {
            return;
        }
        let (wq_cfg, cf_only) = {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            (
                cfg.webquota.clone(),
                cfg.tunnel_kind == TunnelKind::Cloudflare && !cfg.cf_named_tunnel,
            )
        };
        if !wq_cfg.enabled {
            return;
        }
        let (wq_secrets, changed) = {
            let mut sec = state.secrets.lock().unwrap_or_else(|p| p.into_inner());
            let changed = crate::config::ensure_webquota_secrets(&mut sec);
            (crate::webquota::WebQuotaSecrets::from_bundle(&sec), changed)
        };
        if changed {
            let _ = state.persist_secrets();
        }
        if is_stopped(&stop_rx) {
            return;
        }
        state.webquota_remote.set_cloudflare_only(cf_only);
        let tunnel_url = state
            .tunnel_manager
            .state()
            .public_url()
            .map(str::to_string);
        let _ = state
            .webquota
            .enable(&wq_cfg, &wq_secrets, tunnel_url.as_deref())
            .await;
    });
}

pub(super) fn spawn_native_control_plane(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    stop_rx: watch::Receiver<bool>,
) {
    tauri::async_runtime::spawn(async move {
        if is_stopped(&stop_rx) {
            return;
        }
        let _ = tokio::task::spawn_blocking(crate::native_host::heal_native_host_manifests).await;
        if is_stopped(&stop_rx) {
            return;
        }
        let backend: Arc<dyn NativeControlBackend> =
            Arc::new(LingoNativeBackend::new(Some(app), Arc::clone(&state)));
        match crate::native_host::start_native_control_plane(backend).await {
            Ok(nc) => {
                if is_stopped(&stop_rx) {
                    nc.shutdown().await;
                    return;
                }
                state
                    .native_control_port
                    .store(nc.port(), Ordering::SeqCst);
                *state.native_control.lock().await = Some(nc);
            }
            Err(e) => {
                state.log_vault.emit_log(
                    "WARN",
                    "native_host",
                    &format!("Native control plane failed to bind: {}", e),
                );
            }
        }
    });
}

pub(super) fn spawn_server_bind(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    opts: ServerBindOptions,
    mut stop_rx: watch::Receiver<bool>,
) {
    tauri::async_runtime::spawn(async move {
        let st_bind = Arc::clone(&state);
        let bound_ok = run_bind_with_backoff(&[0, 500, 1500], stop_rx.clone(), move |attempt| {
            let st_try = Arc::clone(&st_bind);
            async move {
                match st_try.start_local_mcp_server().await {
                    Ok(_) => Ok(()),
                    Err(e) => {
                        eprintln!(
                            "LingoHub MCP bind attempt {} failed: {}",
                            attempt + 1,
                            e
                        );
                        Err(())
                    }
                }
            }
        })
        .await;

        if is_stopped(&stop_rx) {
            return;
        }

        let auto_kind = if opts.auto_reconnect_tunnel {
            opts.last_active_tunnel_kind
                .filter(|k| *k != TunnelKind::None)
        } else {
            None
        };
        if bound_ok {
            if let Some(kind) = auto_kind {
                start_tunnel_kind_async(app.clone(), Arc::clone(&state), kind);
            } else if opts.auto_connect {
                trigger_tunnel_toggle_async(app.clone(), Arc::clone(&state));
            }
        }
        if !opts.launched_via_autostart
            && (!opts.show_ball || (!opts.auto_connect && auto_kind.is_none()) || !bound_ok)
        {
            if sleep_or_stop(Duration::from_millis(450), &mut stop_rx).await {
                return;
            }
            open_or_focus_main_panel(&app);
        }
        if sleep_or_stop(Duration::from_secs(2), &mut stop_rx).await {
            return;
        }
        crate::platform::trim_working_set();
    });
}

/// Runs a retry backoff sequence that aborts immediately when `stop_rx` signals shutdown.
pub(super) async fn run_bind_with_backoff<F, Fut, E>(
    delays_ms: &[u64],
    mut stop_rx: watch::Receiver<bool>,
    mut try_bind: F,
) -> bool
where
    F: FnMut(usize) -> Fut,
    Fut: Future<Output = Result<(), E>>,
{
    for (attempt, &delay_ms) in delays_ms.iter().enumerate() {
        if delay_ms > 0 && sleep_or_stop(Duration::from_millis(delay_ms), &mut stop_rx).await {
            return false;
        }
        if is_stopped(&stop_rx) {
            return false;
        }
        let res = tokio::select! {
            biased;
            _ = wait_for_stop(&mut stop_rx) => return false,
            r = try_bind(attempt) => r,
        };
        if res.is_ok() {
            return true;
        }
    }
    false
}
