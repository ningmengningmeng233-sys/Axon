use crate::config::WindowBehavior;
use crate::state::AppRuntimeState;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager};

pub(crate) static MAIN_WINDOW_CREATING: AtomicBool = AtomicBool::new(false);
pub(crate) static APPROVE_WINDOW_CREATING: AtomicBool = AtomicBool::new(false);
pub(crate) static DASHBOARD_WINDOW_CREATING: AtomicBool = AtomicBool::new(false);
pub(crate) static DASHBOARD_CLOSE_GEN: AtomicU64 = AtomicU64::new(0);
pub(crate) static EDGE_DOCK_WINDOW_CREATING: AtomicBool = AtomicBool::new(false);
pub(crate) static BALL_MENU_WINDOW_CREATING: AtomicBool = AtomicBool::new(false);
pub(crate) static BALL_MENU_SHOWN_AT_MS: AtomicU64 = AtomicU64::new(0);
pub(crate) static PANEL_BOUNDS_LAST_SAVED_MS: AtomicU64 = AtomicU64::new(0);
pub(crate) static SHUTDOWN_STARTED: AtomicBool = AtomicBool::new(false);
pub(crate) static SHUTDOWN_DONE: AtomicBool = AtomicBool::new(false);

pub(crate) fn hide_and_schedule_dashboard_reclaim(app: &AppHandle, win: &tauri::WebviewWindow) {
    let _ = win.hide();
    crate::platform::suspend_hidden_webview(win);
    crate::platform::trim_working_set();
    let gen = DASHBOARD_CLOSE_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let app_reclaim = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(15)).await;
        if DASHBOARD_CLOSE_GEN.load(Ordering::SeqCst) != gen {
            return;
        }
        if let Some(dwin) = app_reclaim.get_webview_window("dashboard") {
            if !dwin.is_visible().unwrap_or(false) {
                let _ = dwin.destroy();
                tokio::time::sleep(Duration::from_millis(400)).await;
                crate::platform::trim_working_set();
            }
        }
    });
}

pub(crate) fn request_graceful_exit(app: &AppHandle) {
    if SHUTDOWN_DONE.load(Ordering::SeqCst) {
        app.exit(0);
        return;
    }
    if SHUTDOWN_STARTED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let app_clone = app.clone();
    let state_opt = app.try_state::<Arc<AppRuntimeState>>().map(|s| Arc::clone(s.inner()));
    tauri::async_runtime::spawn(async move {
        crate::platform::set_keep_awake(false);
        if let Some(st) = state_opt {
            let _ = tokio::time::timeout(Duration::from_secs(4), async move {
                st.task_watchdog.stop();
                st.approval_gate.trigger_kill_switch();
                let _ = st.jobs.kill_all_jobs();
                st.lan_gate.stop_all().await;
                #[cfg(feature = "private-ext")]
                st.env_shield.watchdog().stop().await;
                let _ = st.tunnel_manager.stop(None).await;
                if let Some(srv) = st.mcp_server.lock().await.take() {
                    let _ = tokio::time::timeout(Duration::from_secs(1), srv.shutdown()).await;
                }
                if let Some(nc) = st.native_control.lock().await.take() {
                    let _ = tokio::time::timeout(Duration::from_secs(1), nc.shutdown()).await;
                }
                #[cfg(feature = "private-ext")]
                let _ = tokio::time::timeout(Duration::from_secs(2), st.webquota.shutdown()).await;
                let _ = st.token_stats.flush_if_dirty();
            })
            .await;
        }
        SHUTDOWN_DONE.store(true, Ordering::SeqCst);
        app_clone.exit(0);
    });
}

pub(crate) fn is_glass_surface_preset(preset: &str, theme: &str) -> bool {
    let p = preset.trim().to_ascii_lowercase();
    if p == "smoked-glass" || p == "emerald-aurora" {
        return true;
    }
    if p.is_empty() && theme.eq_ignore_ascii_case("dark") {
        return true;
    }
    false
}

pub(crate) fn apply_surface_appearance(win: &tauri::WebviewWindow, state: &AppRuntimeState) {
    let (backdrop, opacity, is_dark, use_glass) = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        let theme = cfg.normalized_theme();
        (
            cfg.appearance.windows_backdrop,
            cfg.appearance.glass_opacity,
            theme != "light" && !cfg.appearance.theme_preset.eq_ignore_ascii_case("daylight-crystal"),
            is_glass_surface_preset(&cfg.appearance.theme_preset, &theme),
        )
    };
    if use_glass {
        let _ = state.driver.apply_window_vibrancy(win);
        crate::platform::apply_window_backdrop(win, backdrop, opacity, is_dark);
    } else {
        crate::platform::clear_window_backdrop(win, is_dark);
    }
}

pub(crate) fn embedded_app_icon() -> Option<tauri::image::Image<'static>> {
    tauri::image::Image::from_bytes(include_bytes!("../icons/128x128.png")).ok()
}

pub(crate) fn apply_window_app_icon(app: &AppHandle, win: &tauri::WebviewWindow) {
    if let Some(icon) = embedded_app_icon().or_else(|| app.default_window_icon().cloned()) {
        let _ = win.set_icon(icon);
    }
    crate::platform::apply_window_taskbar_icon(win);
}

pub(crate) fn show_or_create_window_bg(
    app: AppHandle,
    label: &'static str,
    toggle_if_visible: bool,
    after_ready: Option<Box<dyn FnOnce(&AppHandle) + Send>>,
) {
    if let Some(existing) = app.get_webview_window(label) {
        let should_hide = if toggle_if_visible {
            if label == "main" {
                crate::platform::is_panel_foreground_and_healthy(&existing)
            } else {
                existing.is_visible().unwrap_or(false) && !existing.is_minimized().unwrap_or(false)
            }
        } else {
            false
        };
        if should_hide {
            if label == "main" {
                if let (Some(st), Some(bounds)) = (
                    app.try_state::<Arc<AppRuntimeState>>(),
                    crate::platform::capture_window_bounds(&existing),
                ) {
                    if let Err(err) = st.update_config(|cfg| {
                        cfg.panel_bounds = Some(bounds);
                    }) {
                        st.log_vault.emit_log(
                            "WARN",
                            "config",
                            &format!("隐藏主面板时保存窗口位置失败: {}", err),
                        );
                    }
                }
            }
            let _ = existing.hide();
            if label == "dashboard" {
                hide_and_schedule_dashboard_reclaim(&app, &existing);
            } else {
                crate::platform::suspend_hidden_webview(&existing);
                crate::platform::trim_working_set();
            }
            return;
        }
        if label == "dashboard" {
            DASHBOARD_CLOSE_GEN.fetch_add(1, Ordering::SeqCst);
        }
        crate::platform::resume_webview(&existing, label == "edge-dock");
        if label == "main" {
            let (behavior, saved_bounds, ui_zoom) = app
                .try_state::<Arc<AppRuntimeState>>()
                .map(|st| {
                    let cfg = st.config.read().unwrap_or_else(|p| p.into_inner());
                    (cfg.window_behavior, cfg.panel_bounds, cfg.appearance.ui_zoom)
                })
                .unwrap_or((WindowBehavior::Normal, None, 100));
            let zoom_u8 = ui_zoom.clamp(75, 150) as u8;
            let ball_win = app.get_webview_window("ball");
            crate::platform::present_panel_window_with_behavior(
                &existing,
                ball_win.as_ref(),
                behavior,
                saved_bounds,
                zoom_u8,
            );
            crate::platform::apply_ui_zoom(&existing, zoom_u8);
        } else if label == "ball-menu" {
            BALL_MENU_SHOWN_AT_MS.store(crate::monitor::limits::now_unix_ms(), Ordering::SeqCst);
            let menu_h = app
                .try_state::<Arc<AppRuntimeState>>()
                .map(|st| ball_menu_home_height(st.inner()))
                .unwrap_or(232.0);
            let ball_win = app.get_webview_window("ball");
            crate::platform::position_popup_near_ball(&existing, ball_win.as_ref(), 256.0, menu_h);
        } else if label == "edge-dock" {
            let side = app
                .try_state::<Arc<AppRuntimeState>>()
                .map(|st| {
                    st.config
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .edge_dock_side
                        .clone()
                })
                .unwrap_or_else(|| "right".to_string());
            crate::platform::position_edge_dock_window(&existing, &side);
            let _ = existing.show();
        } else {
            if label == "approve" {
                let ui_zoom = app
                    .try_state::<Arc<AppRuntimeState>>()
                    .map(|st| {
                        st.config
                            .read()
                            .unwrap_or_else(|p| p.into_inner())
                            .appearance
                            .ui_zoom
                    })
                    .unwrap_or(100)
                    .clamp(75, 150) as u8;
                crate::platform::apply_ui_zoom(&existing, ui_zoom);
            }
            let _ = existing.unminimize();
            let _ = existing.show();
            if label == "approve" {
                crate::platform::clamp_window_inside_work_area(&existing);
            }
        }
        if label != "edge-dock" && label != "ball-menu" {
            let _ = existing.set_focus();
        }
        if let Some(cb) = after_ready {
            cb(&app);
        }
        return;
    }

    let flag = match label {
        "approve" => &APPROVE_WINDOW_CREATING,
        "dashboard" => &DASHBOARD_WINDOW_CREATING,
        "edge-dock" => &EDGE_DOCK_WINDOW_CREATING,
        "ball-menu" => &BALL_MENU_WINDOW_CREATING,
        _ => &MAIN_WINDOW_CREATING,
    };
    if flag
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    // CRITICAL on Windows WebView2: WebviewWindowBuilder::build() MUST run off the main UI thread
    // (never inside a sync command / menu / tray callback) or COM STA deadlocks permanently.
    let _ = std::thread::Builder::new()
        .name(format!("lingoball-create-{}", label))
        .spawn(move || {
            let created = (|| -> Option<tauri::WebviewWindow> {
                let cfg = app
                    .config()
                    .app
                    .windows
                    .iter()
                    .find(|w| w.label == label)?
                    .clone();
                let built = tauri::WebviewWindowBuilder::from_config(&app, &cfg)
                    .ok()?
                    .build()
                    .ok()?;
                apply_window_app_icon(&app, &built);
                crate::platform::harden_webview_release(&built);
                if let Some(st) = app.try_state::<Arc<AppRuntimeState>>() {
                    let (stealth_on, ui_zoom) = {
                        let c = st.config.read().unwrap_or_else(|p| p.into_inner());
                        (c.stealth.capture_stealth, c.appearance.ui_zoom)
                    };
                    let _ = st.driver.set_capture_stealth(&built, stealth_on);
                    if label != "edge-dock" && label != "ball-menu" {
                        apply_surface_appearance(&built, st.inner());
                    }
                    let zoom_u8 = ui_zoom.clamp(75, 150) as u8;
                    match label {
                        "main" => {
                            crate::platform::reset_zoom_track("main");
                            let (behavior, saved_bounds) = {
                                let c = st.config.read().unwrap_or_else(|p| p.into_inner());
                                (c.window_behavior, c.panel_bounds)
                            };
                            let ball_win = app.get_webview_window("ball");
                            crate::platform::present_panel_window_with_behavior(
                                &built,
                                ball_win.as_ref(),
                                behavior,
                                saved_bounds,
                                zoom_u8,
                            );
                            crate::platform::apply_ui_zoom(&built, zoom_u8);
                        }
                        "approve" => {
                            crate::platform::reset_zoom_track("approve");
                            crate::platform::apply_ui_zoom(&built, zoom_u8);
                            crate::platform::center_window_inside_work_area(&built);
                        }
                        "dashboard" => {
                            crate::platform::apply_ui_zoom(&built, zoom_u8);
                            crate::platform::center_window_inside_work_area(&built);
                        }
                        "ball-menu" => {
                            BALL_MENU_SHOWN_AT_MS.store(
                                crate::monitor::limits::now_unix_ms(),
                                Ordering::SeqCst,
                            );
                            let menu_h = ball_menu_home_height(st.inner());
                            let ball_win = app.get_webview_window("ball");
                            crate::platform::position_popup_near_ball(
                                &built,
                                ball_win.as_ref(),
                                256.0,
                                menu_h,
                            );
                        }
                        "edge-dock" => {
                            let _ = st.driver.set_no_activate(&built, true);
                            let _ = st.driver.set_capture_stealth(&built, stealth_on);
                            let side = st
                                .config
                                .read()
                                .unwrap_or_else(|p| p.into_inner())
                                .edge_dock_side
                                .clone();
                            crate::platform::position_edge_dock_window(&built, &side);
                        }
                        _ => {}
                    }
                }
                if label != "ball-menu" {
                    let _ = built.show();
                }
                if label != "edge-dock" && label != "ball-menu" {
                    let _ = built.set_focus();
                }
                Some(built)
            })();

            flag.store(false, Ordering::SeqCst);

            if created.is_some() {
                if let Some(cb) = after_ready {
                    cb(&app);
                }
            }
        });
}

pub(crate) fn ball_menu_home_height(state: &AppRuntimeState) -> f64 {
    let n_items = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .ball_menu_shortcuts
        .len();
    let rows = (n_items.clamp(1, 6) + 1) / 2;
    188.0 + (rows.max(2) as f64) * 38.0
}

pub(crate) fn toggle_main_panel(app: &AppHandle) {
    show_or_create_window_bg(app.clone(), "main", true, None);
}

pub(crate) fn open_or_focus_main_panel(app: &AppHandle) {
    show_or_create_window_bg(app.clone(), "main", false, None);
}
