use crate::approval_flow::{release_kill_switch_and_sync, trigger_kill_switch_ui};
use crate::config::TunnelKind;
use crate::events::{
    check_cloud_allowed_or_warn, emit_ball_done, emit_ball_state, emit_tunnel_lifecycle,
    EVENT_BALL_VISIBILITY,
};
use crate::state::AppRuntimeState;
use crate::tunnel::TunnelState;
use crate::windows::{request_graceful_exit, show_or_create_window_bg, toggle_main_panel};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};

pub(crate) fn trigger_tunnel_toggle_async(app: AppHandle, state: Arc<AppRuntimeState>) {
    tauri::async_runtime::spawn(async move {
        let phase = state.tunnel_manager.state().phase_name();
        let app_cb = app.clone();
        let state_cb = Arc::clone(&state);
        let cb = Arc::new(move |ts: &TunnelState| {
            emit_tunnel_lifecycle(&app_cb, &state_cb, ts);
        });
        if phase == "Off" || phase == "Error" {
            if !check_cloud_allowed_or_warn(&app, &state) {
                return;
            }
            let (chosen, proxy_mode) = match state.update_config(|cfg| {
                let kind = cfg.tunnel_kind;
                cfg.last_active_tunnel_kind = if kind == TunnelKind::None {
                    None
                } else {
                    Some(kind)
                };
                (kind, cfg.proxy_mode.clone())
            }) {
                Ok(v) => v,
                Err(err) => {
                    state.log_vault.emit_log(
                        "WARN",
                        "config",
                        &format!("保存通道启动配置失败: {}", err),
                    );
                    let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
                    (cfg.tunnel_kind, cfg.proxy_mode.clone())
                }
            };
            let port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
            let provider = state.build_tunnel_provider(chosen);
            let _ = state
                .tunnel_manager
                .start_with_provider(chosen, port, proxy_mode, provider, Some(cb))
                .await;
        } else {
            if let Err(err) = state.update_config(|cfg| {
                cfg.last_active_tunnel_kind = None;
            }) {
                state.log_vault.emit_log(
                    "WARN",
                    "config",
                    &format!("保存通道关闭状态失败: {}", err),
                );
            }
            let _ = state.tunnel_manager.stop(Some(cb)).await;
        }
    });
}

pub(crate) fn start_tunnel_kind_async(app: AppHandle, state: Arc<AppRuntimeState>, chosen: TunnelKind) {
    tauri::async_runtime::spawn(async move {
        if !check_cloud_allowed_or_warn(&app, &state) {
            return;
        }
        let proxy_mode = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .proxy_mode
            .clone();
        let port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
        let provider = state.build_tunnel_provider(chosen);
        let app_cb = app.clone();
        let state_cb = Arc::clone(&state);
        let cb = Arc::new(move |ts: &TunnelState| {
            emit_tunnel_lifecycle(&app_cb, &state_cb, ts);
        });
        let _ = state
            .tunnel_manager
            .start_with_provider(chosen, port, proxy_mode, provider, Some(cb))
            .await;
    });
}

pub(crate) fn handle_menu_action(app: &AppHandle, id: &str) {
    match id {
        "toggle" => toggle_main_panel(app),
        "dashboard" => {
            show_or_create_window_bg(app.clone(), "dashboard", false, None);
        }
        "reset_ball_pos" => {
            if let Some(ball_win) = app.get_webview_window("ball") {
                if let Some((bx, by)) = crate::platform::default_ball_position(&ball_win) {
                    crate::platform::set_window_pos_physical(&ball_win, bx, by);
                    if let Some(st) = app.try_state::<Arc<AppRuntimeState>>() {
                        let st_bg = Arc::clone(st.inner());
                        let _ = tauri::async_runtime::spawn_blocking(move || {
                            if let Err(err) = st_bg.update_config(|cfg| {
                                cfg.show_ball = true;
                                cfg.ball_position = Some((bx, by));
                            }) {
                                st_bg.log_vault.emit_log(
                                    "WARN",
                                    "config",
                                    &format!("重置悬浮球位置保存失败: {}", err),
                                );
                            }
                        });
                    }
                }
                let _ = ball_win.show();
                let _ = app.emit(EVENT_BALL_VISIBILITY, true);
            }
        }
        "toggle_ball" => {
            if let Some(st) = app.try_state::<Arc<AppRuntimeState>>() {
                let next_show = match st.update_config(|cfg| {
                    cfg.show_ball = !cfg.show_ball;
                    cfg.show_ball
                }) {
                    Ok(v) => v,
                    Err(err) => {
                        st.log_vault.emit_log(
                            "WARN",
                            "config",
                            &format!("切换悬浮球显示状态保存失败: {}", err),
                        );
                        st.config.read().unwrap_or_else(|p| p.into_inner()).show_ball
                    }
                };
                if let Some(ball_win) = app.get_webview_window("ball") {
                    if next_show {
                        let _ = ball_win.show();
                    } else {
                        let _ = ball_win.hide();
                    }
                }
                let _ = app.emit(EVENT_BALL_VISIBILITY, next_show);
            }
        }
        "start_stop" => {
            if let Some(st) = app.try_state::<Arc<AppRuntimeState>>() {
                trigger_tunnel_toggle_async(app.clone(), Arc::clone(st.inner()));
            }
        }
        "kill" => {
            if let Some(st) = app.try_state::<Arc<AppRuntimeState>>() {
                if st.approval_gate.is_kill_switched() {
                    release_kill_switch_and_sync(st.inner());
                    emit_ball_state(app, st.inner(), "");
                    emit_ball_done(app, "已恢复", 1500);
                } else {
                    trigger_kill_switch_ui(app, st.inner());
                }
            }
        }
        "quit" => {
            request_graceful_exit(app);
        }
        _ => {}
    }
}
