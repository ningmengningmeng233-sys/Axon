use super::loops::{self, ServerBindOptions};
use super::menu::build_system_tray;
use super::sinks::wire_runtime_sinks;
use crate::config::{AppDataPaths, TunnelKind};
use crate::state::AppRuntimeState;
use crate::windows::{apply_surface_appearance, apply_window_app_icon, show_or_create_window_bg};
use std::sync::Arc;
use tauri::{AppHandle, Manager};
use tokio::sync::watch;

struct StartupSnapshot {
    capture_stealth: bool,
    saved_ball_pos: Option<(i32, i32)>,
    show_ball: bool,
    ball_size: String,
    auto_connect: bool,
    auto_reconnect_tunnel: bool,
    last_active_tunnel_kind: Option<TunnelKind>,
    edge_dock_enabled: bool,
    kill_shortcut: String,
    toggle_shortcut: String,
    ui_zoom: u16,
    ui_locale: String,
}

pub(super) fn run_setup(
    app: &mut tauri::App,
    paths: AppDataPaths,
    stop_rx: watch::Receiver<bool>,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(all(not(debug_assertions), feature = "custom-protocol"))]
    if let Err(reason) = crate::integrity::verify_embedded_bundle_integrity(app.handle()) {
        crate::platform::show_fatal_error(
            "智枢完整性校验失败",
            &format!(
                "{}\n检测到程序资源或品牌标识已被篡改，请获取原版程序后运行。",
                reason
            ),
        );
        return Err(Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            reason,
        )));
    }

    if let Err(e) = paths.ensure_dirs() {
        crate::platform::show_fatal_error(
            "智枢数据目录不可写",
            &format!(
                "无法创建配置与数据目录（{}）：{}\n若当前程序位于 C:\\Program Files 或只读压缩包内，请先解压到桌面普通文件夹后运行。",
                paths.root.display(),
                e
            ),
        );
        return Err(Box::new(e));
    }

    crate::crash_guard::install_panic_hook(paths.root.clone(), paths.logs_dir.clone());
    let state = match AppRuntimeState::init_for_app(paths) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            let rolled_back = crate::updater::swap::emergency_rollback_current_exe_if_pending(
                &format!("初始化运行环境失败: {}", e),
            );
            let msg = if rolled_back {
                format!(
                    "检测到新版初始化异常（{}），已自动回滚恢复上一稳定版本，请重新打开软件。",
                    e
                )
            } else {
                format!("初始化运行环境失败：{}\n请检查数据目录读写权限。", e)
            };
            crate::platform::show_fatal_error("智枢初始化失败", &msg);
            return Err(Box::new(e));
        }
    };
    state.updater.run_startup_self_check(Some(&state.log_vault));
    app.manage(Arc::clone(&state));
    crate::graceful_exit::spawn_graceful_exit_listener(app.handle().clone());

    crate::ext::setup_private_hooks(app.handle(), &state);

    // Self-heal Windows autostart registry path if user moved the portable folder
    {
        use tauri_plugin_autostart::ManagerExt;
        let mgr = app.autolaunch();
        if mgr.is_enabled().unwrap_or(false) {
            let _ = mgr.enable();
        }
    }

    // Re-clamp floating windows inside visible monitors on display/DPI changes
    let app_disp = app.handle().clone();
    let _ = crate::platform::register_display_change(Arc::new(move || {
        for label in ["ball", "main", "approve", "edge-dock"] {
            if let Some(w) = app_disp.get_webview_window(label) {
                crate::platform::clamp_window_inside_work_area(&w);
            }
        }
    }));

    let handle = app.handle().clone();
    let snap = read_startup_snapshot(&state);
    let initial_locale = crate::i18n::parse_locale(&snap.ui_locale);
    crate::i18n::set_current_locale(initial_locale);
    register_shortcuts(&handle, &snap.kill_shortcut, &snap.toggle_shortcut);
    configure_initial_windows(&handle, &state, &snap);
    if initial_locale == crate::i18n::UiLocale::En {
        super::menu::refresh_window_titles_locale(&handle, initial_locale);
    }
    wire_runtime_sinks(&handle, &state, &stop_rx);
    build_system_tray(app);

    let bind_opts = ServerBindOptions {
        show_ball: snap.show_ball,
        auto_connect: snap.auto_connect,
        auto_reconnect_tunnel: snap.auto_reconnect_tunnel,
        last_active_tunnel_kind: snap.last_active_tunnel_kind,
        launched_via_autostart: std::env::args().any(|a| a == "--autostart"),
    };
    loops::spawn_all(handle, state, bind_opts, stop_rx);

    Ok(())
}

fn read_startup_snapshot(state: &AppRuntimeState) -> StartupSnapshot {
    let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
    StartupSnapshot {
        capture_stealth: cfg.stealth.capture_stealth,
        saved_ball_pos: cfg.ball_position,
        show_ball: cfg.show_ball,
        ball_size: cfg.ball_size.clone(),
        auto_connect: cfg.auto_connect,
        auto_reconnect_tunnel: cfg.auto_reconnect_tunnel,
        last_active_tunnel_kind: cfg.last_active_tunnel_kind,
        edge_dock_enabled: cfg.edge_dock_enabled,
        kill_shortcut: cfg.kill_switch_shortcut.clone(),
        toggle_shortcut: cfg.toggle_panel_shortcut.clone(),
        ui_zoom: cfg.appearance.ui_zoom,
        ui_locale: cfg.ui_locale.clone(),
    }
}

fn register_shortcuts(handle: &AppHandle, kill_shortcut: &str, toggle_shortcut: &str) {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    if !kill_shortcut.trim().is_empty() {
        let _ = handle.global_shortcut().register(kill_shortcut);
    }
    if !toggle_shortcut.trim().is_empty() && toggle_shortcut != kill_shortcut {
        let _ = handle.global_shortcut().register(toggle_shortcut);
    }
}

fn configure_initial_windows(
    handle: &AppHandle,
    state: &Arc<AppRuntimeState>,
    snap: &StartupSnapshot,
) {
    if let Some(ball_win) = handle.get_webview_window("ball") {
        apply_window_app_icon(handle, &ball_win);
        crate::platform::harden_webview_release(&ball_win);
        crate::platform::set_webview_low_memory(&ball_win, true);
        let _ = state.driver.set_no_activate(&ball_win, true);
        let _ = state
            .driver
            .set_capture_stealth(&ball_win, snap.capture_stealth);
        crate::platform::set_ball_size_tier(&ball_win, &snap.ball_size);
        if let Some((bx, by)) = snap
            .saved_ball_pos
            .or_else(|| crate::platform::default_ball_position(&ball_win))
        {
            crate::platform::set_window_pos_physical(&ball_win, bx, by);
        }
        if !snap.show_ball {
            let _ = ball_win.hide();
        }
    }
    if let Some(main_win) = handle.get_webview_window("main") {
        apply_window_app_icon(handle, &main_win);
        crate::platform::harden_webview_release(&main_win);
        let _ = state
            .driver
            .set_capture_stealth(&main_win, snap.capture_stealth);
        apply_surface_appearance(&main_win, state);
        crate::platform::apply_ui_zoom(&main_win, snap.ui_zoom.clamp(75, 150) as u8);
        let behavior = state
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .window_behavior;
        let _ = crate::platform::apply_window_behavior(&main_win, behavior);
    }
    if snap.edge_dock_enabled {
        show_or_create_window_bg(handle.clone(), "edge-dock", false, None);
    }
}
