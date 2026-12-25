use crate::approval_flow::handle_approve_window_close_requested;
use crate::ball::handle_ball_native_drop;
use crate::events::{emit_ball_done, emit_ball_state, EVENT_BALL_DROP_HOVER};
use crate::state::AppRuntimeState;
use crate::windows::hide_and_schedule_dashboard_reclaim;
use std::sync::Arc;
use tauri::{Emitter, Manager, Window, WindowEvent};

pub(super) fn handle_window_event(window: &Window, event: &WindowEvent) {
    match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) if window.label() == "main" => {
            handle_main_bounds_changed(window);
        }
        WindowEvent::CloseRequested { api, .. } => {
            handle_close_requested(window, api);
        }
        WindowEvent::Focused(false) if window.label() == "ball-menu" => {
            handle_ball_menu_blur(window);
        }
        WindowEvent::DragDrop(drop_ev) if window.label() == "ball" => {
            handle_ball_drag_drop(window, drop_ev);
        }
        _ => {}
    }
}

fn handle_main_bounds_changed(window: &Window) {
    let app = window.app_handle();
    if let (Some(st), Some(main_win)) = (
        app.try_state::<Arc<AppRuntimeState>>(),
        app.get_webview_window("main"),
    ) {
        if let Some(bounds) = crate::platform::capture_window_bounds(&main_win) {
            let changed = st
                .config
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .panel_bounds
                != Some(bounds);
            if changed {
                let now_ms = crate::monitor::limits::now_unix_ms();
                let _ = st.windows.try_mark_panel_bounds_saved(now_ms, 0);
                st.update_config_deferred(|cfg| {
                    cfg.panel_bounds = Some(bounds);
                });
            }
        }
    }
}

fn handle_close_requested(window: &Window, api: &tauri::CloseRequestApi) {
    let label = window.label();
    if label == "main" {
        let app = window.app_handle();
        if let (Some(st), Some(main_win)) = (
            app.try_state::<Arc<AppRuntimeState>>(),
            app.get_webview_window("main"),
        ) {
            if let Some(bounds) = crate::platform::capture_window_bounds(&main_win) {
                st.update_config_deferred(|cfg| {
                    cfg.panel_bounds = Some(bounds);
                });
            }
            // Hide & natively suspend main panel for <10ms instant reopen at 0% idle cost
            api.prevent_close();
            crate::platform::hide_window_native(&main_win);
            crate::platform::suspend_hidden_webview(&main_win);
            crate::platform::trim_working_set();
        } else {
            api.prevent_close();
            let _ = window.hide();
        }
    } else if label == "dashboard" {
        // Hide & suspend immediately; auto-destroy after 15s idle to reclaim ~150MB RAM
        api.prevent_close();
        let app = window.app_handle();
        if let Some(dwin) = app.get_webview_window("dashboard") {
            hide_and_schedule_dashboard_reclaim(app, &dwin);
        } else {
            let _ = window.hide();
        }
    } else if label == "ball" || label == "edge-dock" || label == "ball-menu" {
        // Never allow OS/Alt+F4 to permanently destroy floating ball, edge dock, or popup menu
        api.prevent_close();
        let _ = window.hide();
    } else if label == "approve" {
        let app = window.app_handle();
        if let Some(st) = app.try_state::<Arc<AppRuntimeState>>() {
            let denied = handle_approve_window_close_requested(st.inner());
            if denied > 0 {
                emit_ball_done(app, "已拒绝", 1500);
            }
            emit_ball_state(app, st.inner(), "");
        }
        crate::platform::trim_working_set();
    }
}

fn handle_ball_menu_blur(window: &Window) {
    let shown_at = window
        .app_handle()
        .try_state::<Arc<AppRuntimeState>>()
        .map(|st| st.windows.ball_menu_shown_at_ms())
        .unwrap_or(0);
    let elapsed = crate::monitor::limits::now_unix_ms().saturating_sub(shown_at);
    if elapsed > 400 {
        if let Some(mw) = window.app_handle().get_webview_window("ball-menu") {
            crate::platform::hide_popup_window(&mw);
        } else {
            let _ = window.hide();
        }
    }
}

fn handle_ball_drag_drop(window: &Window, drop_ev: &tauri::DragDropEvent) {
    match drop_ev {
        tauri::DragDropEvent::Enter { .. } => {
            let _ = window.app_handle().emit(EVENT_BALL_DROP_HOVER, true);
        }
        tauri::DragDropEvent::Leave => {
            let _ = window.app_handle().emit(EVENT_BALL_DROP_HOVER, false);
        }
        tauri::DragDropEvent::Drop { paths, .. } => {
            let _ = window.app_handle().emit(EVENT_BALL_DROP_HOVER, false);
            if let Some(first) = paths.first() {
                handle_ball_native_drop(window.app_handle().clone(), first.clone());
            }
        }
        _ => {}
    }
}
