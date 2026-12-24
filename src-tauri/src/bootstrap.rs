use crate::approval_flow::{
    approval_payload_from_request, focus_or_open_approval, handle_approve_window_close_requested,
    trigger_kill_switch_ui,
};
use crate::ball::handle_ball_native_drop;
use crate::config::{AppDataPaths, TunnelKind};
use crate::events::{
    emit_ball_done, emit_ball_progress_owned, emit_ball_state, emit_ball_warn,
    monitor_snapshot_fingerprint, EVENT_ACTIVITY, EVENT_APPROVAL_REQUEST, EVENT_BALL_DROP_HOVER,
    EVENT_BALL_LIVE_PULSE, EVENT_BALL_PASSTHROUGH, EVENT_BALL_PROGRESS,
    EVENT_BRIDGE_FINGERPRINT_UPDATED, EVENT_MCP_CONNECTED, EVENT_MCP_UNAUTHORIZED,
    EVENT_MONITOR_UPDATED, EVENT_REMOTE_CONFIG_UPDATED, EVENT_TASK_COMPLETED, EVENT_TOKEN_STATS,
};
use crate::native_backend::LingoNativeBackend;
use crate::native_host::NativeControlBackend;
use crate::state::AppRuntimeState;
use crate::tray::{handle_menu_action, start_tunnel_kind_async, trigger_tunnel_toggle_async};
use crate::windows::{
    apply_surface_appearance, apply_window_app_icon, embedded_app_icon,
    hide_and_schedule_dashboard_reclaim, open_or_focus_main_panel, request_graceful_exit,
    show_or_create_window_bg, toggle_main_panel, BALL_MENU_SHOWN_AT_MS, PANEL_BOUNDS_LAST_SAVED_MS,
    SHUTDOWN_DONE,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Emitter, Manager, RunEvent, WindowEvent,
};

pub(crate) fn run() {
    if std::env::args().any(|a| a == "--signal-exit") {
        let _ = crate::graceful_exit::signal_named_exit_event(
            crate::graceful_exit::GRACEFUL_EXIT_EVENT_NAME,
        );
        return;
    }

    let paths = match AppDataPaths::resolve_current() {
        Ok(p) => {
            p.apply_webview2_env();
            p
        }
        Err(e) => {
            crate::platform::show_fatal_error(
                "智枢 试验版启动失败",
                &format!("无法定位程序或数据目录：{}\n请将其解压到非系统保护的普通文件夹（例如桌面）后重试。", e),
            );
            return;
        }
    };

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            open_or_focus_main_panel(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--autostart"]),
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        use std::str::FromStr;
                        use tauri_plugin_global_shortcut::Shortcut;
                        if let Some(state) = app.try_state::<Arc<AppRuntimeState>>() {
                            let (kill_str, toggle_str) = {
                                let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
                                (
                                    cfg.kill_switch_shortcut.clone(),
                                    cfg.toggle_panel_shortcut.clone(),
                                )
                            };
                            let is_kill = Shortcut::from_str(&kill_str)
                                .map(|s| s == *shortcut)
                                .unwrap_or(false);
                            if is_kill {
                                trigger_kill_switch_ui(app, state.inner());
                                return;
                            }
                            let is_toggle = Shortcut::from_str(&toggle_str)
                                .map(|s| s == *shortcut)
                                .unwrap_or(false);
                            if is_toggle {
                                toggle_main_panel(app);
                            }
                        }
                    }
                })
                .build(),
        )
        .invoke_handler(crate::ipc::invoke_handler())
        .on_menu_event(|app, event| {
            handle_menu_action(app, event.id.as_ref());
        })
        .on_window_event(|window, event| match event {
            WindowEvent::Moved(_) | WindowEvent::Resized(_) if window.label() == "main" => {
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
                            let prev = PANEL_BOUNDS_LAST_SAVED_MS.load(Ordering::Relaxed);
                            if now_ms.saturating_sub(prev) >= 500
                                && PANEL_BOUNDS_LAST_SAVED_MS
                                    .compare_exchange(
                                        prev,
                                        now_ms,
                                        Ordering::SeqCst,
                                        Ordering::Relaxed,
                                    )
                                    .is_ok()
                            {
                                if let Err(err) = st.update_config(|cfg| {
                                    cfg.panel_bounds = Some(bounds);
                                }) {
                                    st.log_vault.emit_log(
                                        "WARN",
                                        "config",
                                        &format!("保存主面板窗口尺寸失败: {}", err),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            WindowEvent::CloseRequested { api, .. } => {
                let label = window.label();
                if label == "main" {
                    let app = window.app_handle();
                    if let (Some(st), Some(main_win)) = (
                        app.try_state::<Arc<AppRuntimeState>>(),
                        app.get_webview_window("main"),
                    ) {
                        if let Some(bounds) = crate::platform::capture_window_bounds(&main_win) {
                            if let Err(err) = st.update_config(|cfg| {
                                cfg.panel_bounds = Some(bounds);
                            }) {
                                st.log_vault.emit_log(
                                    "WARN",
                                    "config",
                                    &format!("关闭主面板时保存窗口尺寸失败: {}", err),
                                );
                            }
                        }
                        // Hide & natively suspend main panel for <10ms instant reopen at 0% idle cost
                        api.prevent_close();
                        let _ = main_win.hide();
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
            WindowEvent::Focused(false) if window.label() == "ball-menu" => {
                let elapsed = crate::monitor::limits::now_unix_ms()
                    .saturating_sub(BALL_MENU_SHOWN_AT_MS.load(Ordering::SeqCst));
                if elapsed > 400 {
                    if let Some(mw) = window.app_handle().get_webview_window("ball-menu") {
                        crate::platform::hide_popup_window(&mw);
                    } else {
                        let _ = window.hide();
                    }
                }
            }
            WindowEvent::DragDrop(drop_ev) if window.label() == "ball" => match drop_ev {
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
            },
            _ => {}
        })
        .setup(move |app| {
            #[cfg(all(not(debug_assertions), feature = "custom-protocol"))]
            if let Err(reason) = crate::integrity::verify_embedded_bundle_integrity(app.handle()) {
                crate::platform::show_fatal_error(
                    "智枢 试验版完整性校验失败",
                    &format!("{}\n检测到程序资源或品牌标识已被篡改，请获取原版程序后运行。", reason),
                );
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    reason,
                )));
            }
            if let Err(e) = paths.ensure_dirs() {
                crate::platform::show_fatal_error(
                    "智枢数据目录不可写",
                    &format!("无法创建配置与数据目录（{}）：{}\n若当前程序位于 C:\\Program Files 或只读压缩包内，请先解压到桌面普通文件夹后运行。", paths.root.display(), e),
                );
                return Err(Box::new(e));
            }
            crate::crash_guard::install_panic_hook(paths.root.clone(), paths.logs_dir.clone());
            let state_for_setup = match AppRuntimeState::init_for_app(paths) {
                Ok(s) => Arc::new(s),
                Err(e) => {
                    crate::platform::show_fatal_error(
                        "智枢初始化失败",
                        &format!("初始化运行环境失败：{}\n请检查数据目录读写权限。", e),
                    );
                    return Err(Box::new(e));
                }
            };
            app.manage(Arc::clone(&state_for_setup));
            crate::graceful_exit::spawn_graceful_exit_listener(app.handle().clone());
            #[cfg(feature = "private-ext")]
            {
                let app_handle_for_shield = app.handle().clone();
                state_for_setup.env_shield.watchdog().set_trip_hook(move |ch, reason| {
                    let _ = app_handle_for_shield.emit(
                        "env-shield-tripped",
                        serde_json::json!({ "channel_id": ch, "reason": reason }),
                    );
                });
            }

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

            // Wire 401 unauthorized token alert to floating ball + main panel
            {
                let app_401 = app.handle().clone();
                let last_401_ms = Arc::new(AtomicU64::new(0));
                state_for_setup.auth.set_unauthorized_callback(Some(Arc::new(move |_path| {
                    let now = crate::monitor::limits::now_unix_ms();
                    let prev = last_401_ms.load(Ordering::Relaxed);
                    if now.saturating_sub(prev) >= 15_000
                        && last_401_ms
                            .compare_exchange(prev, now, Ordering::SeqCst, Ordering::Relaxed)
                            .is_ok()
                    {
                        let _ = app_401.emit(EVENT_MCP_UNAUTHORIZED, ());
                        emit_ball_warn(&app_401, "连接密码已更新 · 点我复制新地址", 5200);
                    }
                })));
            }

            let handle = app.handle().clone();

            // Register global shortcuts: Kill Switch + Toggle Panel
            let (
                stealth,
                saved_ball_pos,
                show_ball,
                ball_size,
                auto_connect,
                auto_reconnect_tunnel,
                last_active_tunnel_kind,
                edge_dock_enabled,
                kill_shortcut,
                toggle_shortcut,
                ui_zoom,
            ) = {
                let cfg = state_for_setup
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner());
                (
                    cfg.stealth.clone(),
                    cfg.ball_position,
                    cfg.show_ball,
                    cfg.ball_size.clone(),
                    cfg.auto_connect,
                    cfg.auto_reconnect_tunnel,
                    cfg.last_active_tunnel_kind,
                    cfg.edge_dock_enabled,
                    cfg.kill_switch_shortcut.clone(),
                    cfg.toggle_panel_shortcut.clone(),
                    cfg.appearance.ui_zoom,
                )
            };
            {
                use tauri_plugin_global_shortcut::GlobalShortcutExt;
                if !kill_shortcut.trim().is_empty() {
                    let _ = handle.global_shortcut().register(kill_shortcut.as_str());
                }
                if !toggle_shortcut.trim().is_empty() && toggle_shortcut != kill_shortcut {
                    let _ = handle.global_shortcut().register(toggle_shortcut.as_str());
                }
            }
            if let Some(ball_win) = handle.get_webview_window("ball") {
                apply_window_app_icon(&handle, &ball_win);
                crate::platform::harden_webview_release(&ball_win);
                crate::platform::set_webview_low_memory(&ball_win, true);
                let _ = state_for_setup.driver.set_no_activate(&ball_win, true);
                let _ = state_for_setup
                    .driver
                    .set_capture_stealth(&ball_win, stealth.capture_stealth);
                crate::platform::set_ball_size_tier(&ball_win, &ball_size);
                if let Some((bx, by)) = saved_ball_pos.or_else(|| crate::platform::default_ball_position(&ball_win)) {
                    crate::platform::set_window_pos_physical(&ball_win, bx, by);
                }
                if !show_ball {
                    let _ = ball_win.hide();
                }
            }
            if let Some(main_win) = handle.get_webview_window("main") {
                apply_window_app_icon(&handle, &main_win);
                crate::platform::harden_webview_release(&main_win);
                let _ = state_for_setup
                    .driver
                    .set_capture_stealth(&main_win, stealth.capture_stealth);
                apply_surface_appearance(&main_win, &state_for_setup);
                crate::platform::apply_ui_zoom(&main_win, ui_zoom.clamp(75, 150) as u8);
                let behavior = state_for_setup
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .window_behavior;
                let _ = crate::platform::apply_window_behavior(&main_win, behavior);
            }
            if edge_dock_enabled {
                show_or_create_window_bg(handle.clone(), "edge-dock", false, None);
            }

            #[cfg(feature = "private-ext")]
            {
                let st_wq = Arc::clone(&state_for_setup);
                tauri::async_runtime::spawn(async move {
                    let (wq_cfg, cf_only) = {
                        let cfg = st_wq.config.read().unwrap_or_else(|p| p.into_inner());
                        (
                            cfg.webquota.clone(),
                            cfg.tunnel_kind == TunnelKind::Cloudflare && !cfg.cf_named_tunnel,
                        )
                    };
                    if wq_cfg.enabled {
                        let (wq_secrets, changed) = {
                            let mut sec = st_wq.secrets.lock().unwrap_or_else(|p| p.into_inner());
                            let changed = crate::config::ensure_webquota_secrets(&mut sec);
                            (crate::webquota::WebQuotaSecrets::from_bundle(&sec), changed)
                        };
                        if changed {
                            let _ = st_wq.persist_secrets();
                        }
                        st_wq.webquota_remote.set_cloudflare_only(cf_only);
                        let tunnel_url = st_wq
                            .tunnel_manager
                            .state()
                            .public_url()
                            .map(str::to_string);
                        let _ = st_wq
                            .webquota
                            .enable(&wq_cfg, &wq_secrets, tunnel_url.as_deref())
                            .await;
                    }
                });
            }

            {
                let st_nc = Arc::clone(&state_for_setup);
                let app_nc = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = tokio::task::spawn_blocking(crate::native_host::heal_native_host_manifests).await;
                    let backend: Arc<dyn NativeControlBackend> =
                        Arc::new(LingoNativeBackend::new(Some(app_nc), Arc::clone(&st_nc)));
                    match crate::native_host::start_native_control_plane(backend).await {
                        Ok(nc) => {
                            st_nc
                                .native_control_port
                                .store(nc.port(), Ordering::SeqCst);
                            *st_nc.native_control.lock().await = Some(nc);
                        }
                        Err(e) => {
                            st_nc.log_vault.emit_log(
                                "WARN",
                                "native_host",
                                &format!("Native control plane failed to bind: {}", e),
                            );
                        }
                    }
                });
            }

            // Wire token stats live events & debounced background persistence (500ms coalesced)
            {
                let app_tok = handle.clone();
                state_for_setup
                    .token_stats
                    .set_update_callback(Arc::new(move |snap| {
                        let _ = app_tok.emit(EVENT_TOKEN_STATS, snap);
                    }));
                Arc::clone(&state_for_setup.token_stats).spawn_flush_loop();
            }

            // Wire live activity & floating-ball progress capsule sinks
            {
                let app_act = handle.clone();
                let st_act = Arc::clone(&state_for_setup);
                state_for_setup
                    .mcp_service
                    .set_activity_sink(Arc::new(move |ev| {
                        let _ = app_act.emit(EVENT_ACTIVITY, ev.clone());
                        let ws_id = st_act.active_workspace_id();
                        st_act
                            .task_watchdog
                            .record_mcp_activity(st_act.jobs.active_job_count(&ws_id), &ev.tool);
                    }));
                let app_wd = handle.clone();
                let app_pulse = handle.clone();
                let st_pulse = Arc::clone(&state_for_setup);
                let last_fast_refresh_ms = Arc::new(AtomicU64::new(0));
                state_for_setup.task_watchdog.start(
                    move |ev| {
                        let _ = app_wd.emit(EVENT_TASK_COMPLETED, ev.clone());
                        emit_ball_progress_owned(&app_wd, ev.summary.clone(), "done", 4200);
                    },
                    move |pulse| {
                        let _ = app_pulse.emit(EVENT_BALL_LIVE_PULSE, pulse);
                        let ui_visible = ["main", "dashboard"].iter().any(|lbl| {
                            app_pulse
                                .get_webview_window(lbl)
                                .and_then(|w| w.is_visible().ok())
                                .unwrap_or(false)
                        });
                        if !ui_visible {
                            return;
                        }
                        let now_ms = crate::monitor::limits::now_unix_ms();
                        let prev = last_fast_refresh_ms.load(Ordering::Relaxed);
                        if now_ms.saturating_sub(prev) >= 12_000
                            && last_fast_refresh_ms
                                .compare_exchange(prev, now_ms, Ordering::SeqCst, Ordering::Relaxed)
                                .is_ok()
                        {
                            let app_r = app_pulse.clone();
                            let st_r = Arc::clone(&st_pulse);
                            tauri::async_runtime::spawn(async move {
                                let cfg = st_r
                                    .config
                                    .read()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .clone();
                                let lb_stats = st_r.token_stats.snapshot();
                                let snap = st_r.monitor.refresh_usage(false, &cfg, &lb_stats).await;
                                let _ = app_r.emit(EVENT_MONITOR_UPDATED, &snap);
                            });
                        }
                    },
                );
                let app_prog = handle.clone();
                state_for_setup
                    .mcp_service
                    .set_progress_sink(Arc::new(move |payload| {
                        // Only surface important notifications (approval / warn) on the floating capsule;
                        // routine read/write/done activity stays quiet on the orb ring and logs in the panel.
                        if matches!(payload.kind.as_str(), "approval" | "warn") {
                            let _ = app_prog.emit(EVENT_BALL_PROGRESS, payload.clone());
                        }
                    }));
            }

            // Wire bridge fingerprint update sink (notifies dashboard on new peer / handshake / quiz)
            {
                let app_fp = handle.clone();
                state_for_setup
                    .mcp_service
                    .set_bridge_fp_sink(Arc::new(move || {
                        let _ = app_fp.emit(EVENT_BRIDGE_FINGERPRINT_UPDATED, ());
                    }));
            }

            // Wire legal MCP client connected feedback (F07: bubble once per workspace, always update panel banner)
            {
                let app_conn = handle.clone();
                let st_conn = Arc::clone(&state_for_setup);
                state_for_setup
                    .mcp_service
                    .set_mcp_connected_sink(Arc::new(move |ws_id, folder_name, tool_name| {
                        let ev = st_conn.record_legal_mcp_connection(ws_id, folder_name, tool_name);
                        let _ = app_conn.emit(EVENT_MCP_CONNECTED, &ev);
                        if ev.first_time {
                            emit_ball_done(&app_conn, "云电脑已经连上了", 4200);
                        }
                    }));
            }

            // Wire desktop approval UI sink (FIFO queue-safe: never overwrites active dialog mid-edit)
            {
                let app_ap = handle.clone();
                let st_ap = Arc::clone(&state_for_setup);
                state_for_setup.mcp_service.set_approval_sink(Arc::new(move |req| {
                    let is_head = st_ap
                        .approval_gate
                        .next_pending_request()
                        .map(|r| r.id == req.id)
                        .unwrap_or(true);
                    let payload = approval_payload_from_request(req);
                    if is_head {
                        let _ = app_ap.emit(EVENT_APPROVAL_REQUEST, payload.clone());
                    }
                    emit_ball_state(&app_ap, &st_ap, "待审批");
                    // Queue arrivals must not refocus the current dialog or disrupt editing.
                    if !is_head { return; }
                    let st_ready = Arc::clone(&st_ap);
                    show_or_create_window_bg(
                        app_ap.clone(),
                        "approve",
                        false,
                        Some(Box::new(move |app_ready| {
                            let app_delayed = app_ready.clone();
                            let st_delayed = Arc::clone(&st_ready);
                            tauri::async_runtime::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(300)).await;
                                if let Some(head) = st_delayed.approval_gate.next_pending_request() {
                                    let _ = app_delayed.emit(
                                        EVENT_APPROVAL_REQUEST,
                                        approval_payload_from_request(&head),
                                    );
                                }
                            });
                        })),
                    );
                }));

                let app_rem = handle.clone();
                let st_rem = Arc::clone(&state_for_setup);
                state_for_setup.approval_gate.set_reminder_sink(Arc::new(move |_req| {
                    emit_ball_progress_owned(
                        &app_rem,
                        "审批已等待超 10 分钟，请点开确认".to_string(),
                        "approval",
                        0,
                    );
                    focus_or_open_approval(&app_rem, &st_rem);
                    crate::platform::send_system_notification(
                        "智枢有操作等你确认",
                        "已等待超过 10 分钟，请点开桌面确认窗决定是否放行。",
                    );
                }));

                let app_settled = handle.clone();
                let st_settled = Arc::clone(&state_for_setup);
                state_for_setup.mcp_service.set_approval_settled_sink(Arc::new(move |_dec| {
                    if let Some(next_req) = st_settled.approval_gate.next_pending_request() {
                        let _ = app_settled.emit(
                            EVENT_APPROVAL_REQUEST,
                            approval_payload_from_request(&next_req),
                        );
                    } else if let Some(win) = app_settled.get_webview_window("approve") {
                        let _ = win.destroy();
                    }
                    emit_ball_state(&app_settled, &st_settled, "");
                }));
            }

            // Build system tray (menu events are handled once globally on Builder::on_menu_event)
            if let Ok(item_toggle) = MenuItem::with_id(&handle, "toggle", "显示/隐藏面板", true, None::<&str>) {
                if let Ok(item_dash) = MenuItem::with_id(&handle, "dashboard", "打开用量统计", true, None::<&str>) {
                    if let Ok(item_ball) = MenuItem::with_id(&handle, "toggle_ball", "显示 / 隐藏悬浮球", true, None::<&str>) {
                        if let Ok(item_reset_ball) = MenuItem::with_id(&handle, "reset_ball_pos", "找回悬浮球位置", true, None::<&str>) {
                            if let Ok(item_start) = MenuItem::with_id(&handle, "start_stop", "开始 / 停止连接", true, None::<&str>) {
                                if let Ok(item_kill) = MenuItem::with_id(&handle, "kill", "立刻断开", true, None::<&str>) {
                                    if let Ok(item_quit) = MenuItem::with_id(&handle, "quit", "退出智枢", true, None::<&str>) {
                                        if let Ok(menu) = Menu::with_items(
                                            &handle,
                                            &[
                                                &item_toggle,
                                                &item_dash,
                                                &item_ball,
                                                &item_reset_ball,
                                                &item_start,
                                                &item_kill,
                                                &item_quit,
                                            ],
                                        ) {
                                            let mut tray = TrayIconBuilder::with_id("main-tray")
                                                .menu(&menu)
                                                .show_menu_on_left_click(false)
                                                .tooltip("智枢 试验版 · LingoHub — 未连接");
                                            if let Some(icon) = embedded_app_icon().or_else(|| app.default_window_icon().cloned()) {
                                                tray = tray.icon(icon);
                                            }
                                            let _ = tray
                                                .on_tray_icon_event(|tray, event| {
                                                    if let TrayIconEvent::Click {
                                                        button: MouseButton::Left,
                                                        button_state: MouseButtonState::Up,
                                                        ..
                                                    } = event
                                                    {
                                                        toggle_main_panel(tray.app_handle());
                                                    }
                                                })
                                                .build(app);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Start local MCP server asynchronously with retry backoff & auto-recover last active tunnel
            let st_srv = Arc::clone(&state_for_setup);
            let app_auto = handle.clone();
            let launched_via_autostart = std::env::args().any(|a| a == "--autostart");
            tauri::async_runtime::spawn(async move {
                let mut bound_ok = false;
                for (attempt, delay_ms) in [0u64, 500, 1500].into_iter().enumerate() {
                    if delay_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    }
                    match st_srv.start_local_mcp_server().await {
                        Ok(_) => {
                            bound_ok = true;
                            break;
                        }
                        Err(e) => {
                            eprintln!(
                                "LingoHub MCP bind attempt {} failed: {}",
                                attempt + 1,
                                e
                            );
                        }
                    }
                }
                let auto_kind = if auto_reconnect_tunnel {
                    last_active_tunnel_kind.filter(|k| *k != TunnelKind::None)
                } else {
                    None
                };
                if bound_ok {
                    if let Some(kind) = auto_kind {
                        start_tunnel_kind_async(app_auto.clone(), Arc::clone(&st_srv), kind);
                    } else if auto_connect {
                        trigger_tunnel_toggle_async(app_auto.clone(), Arc::clone(&st_srv));
                    }
                }
                if !launched_via_autostart && (!show_ball || (!auto_connect && auto_kind.is_none()) || !bound_ok) {
                    tokio::time::sleep(Duration::from_millis(450)).await;
                    open_or_focus_main_panel(&app_auto);
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                crate::platform::trim_working_set();
            });

            // Background remote config fetch loop (1.5s startup delay, then every 24h)
            {
                let st_rc = Arc::clone(&state_for_setup);
                let app_rc = handle.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    loop {
                        if SHUTDOWN_DONE.load(Ordering::SeqCst) {
                            break;
                        }
                        let mode = st_rc
                            .config
                            .read()
                            .unwrap_or_else(|p| p.into_inner())
                            .proxy_mode
                            .clone();
                        let updated = st_rc
                            .remote_config
                            .refresh(&mode, Some(&st_rc.log_vault))
                            .await;
                        if updated {
                            let snap = st_rc.remote_config.snapshot();
                            let _ = app_rc.emit(EVENT_REMOTE_CONFIG_UPDATED, &snap);
                        }
                        let total_secs = crate::remote_config::REMOTE_CONFIG_REFRESH_INTERVAL.as_secs();
                        let mut waited = 0u64;
                        while waited < total_secs {
                            if SHUTDOWN_DONE.load(Ordering::SeqCst) {
                                return;
                            }
                            let step = (total_secs - waited).min(30);
                            tokio::time::sleep(Duration::from_secs(step)).await;
                            waited += step;
                        }
                    }
                });
            }

            // Background full-machine AI usage & limits refresh loop (foreground-aware + deduped emit)
            {
                let st_mon = Arc::clone(&state_for_setup);
                let app_mon = handle.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    let mut last_limits_refresh_ms: u64 = 0;
                    let mut last_emit_fp: Option<u64> = None;
                    loop {
                        let cfg_snap = st_mon
                            .config
                            .read()
                            .unwrap_or_else(|p| p.into_inner())
                            .clone();
                        let lb_stats = st_mon.token_stats.snapshot();
                        let any_ui_visible = ["ball", "main", "dashboard", "edge-dock"].iter().any(|lbl| {
                            app_mon
                                .get_webview_window(lbl)
                                .and_then(|w| w.is_visible().ok())
                                .unwrap_or(false)
                        });
                        let last_seen_day = crate::token_stats::current_local_stamp().epoch_days;
                        let now_ms = crate::monitor::limits::now_unix_ms();
                        let limits_due = last_limits_refresh_ms == 0
                            || now_ms.saturating_sub(last_limits_refresh_ms) >= 300_000;
                        if limits_due {
                            last_limits_refresh_ms = now_ms;
                        }

                        // Decouple fast quota/balance probing from cold-start tokscale scanning so
                        // monitor_cache.json & daily_spend.json are persisted within ~1.5-2s of launch.
                        st_mon
                            .monitor
                            .sync_lingoball_today_tokens(lb_stats.today.total_tokens);
                        let (_snap_usage, snap_limits_opt) = tokio::join!(
                            st_mon.monitor.refresh_usage(false, &cfg_snap, &lb_stats),
                            async {
                                if !limits_due {
                                    return None;
                                }
                                let stored = st_mon
                                    .limit_credentials
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .clone();
                                let prev = st_mon.monitor.get_snapshot().limits;
                                let lims = crate::monitor::limits::refresh_all_limits_with_options(
                                    &stored,
                                    &prev,
                                    None,
                                    &cfg_snap.monitor.enabled_limit_providers,
                                    &cfg_snap.proxy_mode,
                                    cfg_snap.monitor.allow_third_party_cred_scan,
                                )
                                .await;
                                let snap2 = st_mon.monitor.update_limits(lims);
                                if any_ui_visible {
                                    let _ = app_mon.emit(EVENT_MONITOR_UPDATED, &snap2);
                                }
                                Some(snap2)
                            }
                        );

                        if any_ui_visible {
                            if let Some(ref snap_limits) = snap_limits_opt {
                                last_emit_fp = Some(monitor_snapshot_fingerprint(snap_limits));
                            }
                        }
                        let latest_snap = st_mon.monitor.get_snapshot();
                        let fp = monitor_snapshot_fingerprint(&latest_snap);
                        if any_ui_visible && last_emit_fp != Some(fp) {
                            last_emit_fp = Some(fp);
                            let _ = app_mon.emit(EVENT_MONITOR_UPDATED, &latest_snap);
                        }

                        let ui_foreground = ["main", "dashboard"].iter().any(|lbl| {
                            app_mon
                                .get_webview_window(lbl)
                                .map(|w| crate::platform::is_window_foreground(&w))
                                .unwrap_or(false)
                        });
                        let ui_visible = ["main", "dashboard"].iter().any(|lbl| {
                            app_mon
                                .get_webview_window(lbl)
                                .and_then(|w| w.is_visible().ok())
                                .unwrap_or(false)
                        });
                        let base_interval = cfg_snap.monitor.refresh_interval_sec.clamp(30, 3600) as u64;
                        let target_secs = if ui_foreground {
                            base_interval.max(180)
                        } else if ui_visible {
                            base_interval.max(600)
                        } else {
                            // Hidden / ball-only: stretch background check to 30 min (metadata sentinel skips
                            // tokscale completely when nothing changed; manual Refresh always works instantly).
                            base_interval.max(1800)
                        };

                        let mut waited = 0u64;
                        while waited < target_secs {
                            let step = (target_secs - waited).min(15);
                            tokio::time::sleep(Duration::from_secs(step)).await;
                            waited += step;
                            if crate::token_stats::current_local_stamp().epoch_days != last_seen_day {
                                break;
                            }
                            // If user focuses main/dashboard after >= 3 min since last scan, wake promptly
                            if waited >= 180
                                && ["main", "dashboard"].iter().any(|lbl| {
                                    app_mon
                                        .get_webview_window(lbl)
                                        .map(|w| crate::platform::is_window_foreground(&w))
                                        .unwrap_or(false)
                                })
                            {
                                break;
                            }
                        }
                    }
                });
            }

            // Register OS sleep/resume health check hook (recovers BOTH tunnel AND stale AI telemetry)
            let st_pow = Arc::clone(&state_for_setup);
            let app_pow = handle.clone();
            let _ = state_for_setup.driver.register_power_resume(Arc::new(move || {
                let st_clone = Arc::clone(&st_pow);
                let app_clone = app_pow.clone();
                tauri::async_runtime::spawn(async move {
                    st_clone.tunnel_manager.trigger_power_resume_check().await;
                    let cfg_snap = st_clone
                        .config
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .clone();
                    let lb_stats = st_clone.token_stats.snapshot();
                    let snap = st_clone
                        .monitor
                        .refresh_usage(false, &cfg_snap, &lb_stats)
                        .await;
                    let _ = app_clone.emit(EVENT_MONITOR_UPDATED, &snap);
                });
            }));

            // Fullscreen auto-hide polling loop (2s interval; avoid periodic working-set trim thrashing)
            let app_fs = handle.clone();
            let st_fs = Arc::clone(&state_for_setup);
            tauri::async_runtime::spawn(async move {
                let mut hidden_for_fs = false;
                loop {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    let (hide_fs, ball_enabled) = {
                        let cfg = st_fs.config.read().unwrap_or_else(|p| p.into_inner());
                        (cfg.stealth.hide_fullscreen, cfg.show_ball)
                    };
                    if !ball_enabled {
                        continue;
                    }
                    if !hide_fs {
                        if hidden_for_fs {
                            if let Some(ball) = app_fs.get_webview_window("ball") {
                                let _ = ball.show();
                            }
                            if let Some(edge) = app_fs.get_webview_window("edge-dock") {
                                let _ = edge.show();
                            }
                            hidden_for_fs = false;
                        }
                        continue;
                    }
                    #[cfg(windows)]
                    let ball_hwnd = app_fs
                        .get_webview_window("ball")
                        .and_then(|w| w.hwnd().ok())
                        .map(|h| h.0 as isize);
                    #[cfg(not(windows))]
                    let ball_hwnd: Option<isize> = None;
                    let fs_active = st_fs.driver.is_fullscreen_active(ball_hwnd);
                    if fs_active && !hidden_for_fs {
                        if let Some(ball) = app_fs.get_webview_window("ball") {
                            let _ = ball.hide();
                        }
                        if let Some(edge) = app_fs.get_webview_window("edge-dock") {
                            let _ = edge.hide();
                        }
                        hidden_for_fs = true;
                    } else if !fs_active && hidden_for_fs {
                        if let Some(ball) = app_fs.get_webview_window("ball") {
                            let _ = ball.show();
                        }
                        if let Some(edge) = app_fs.get_webview_window("edge-dock") {
                            let _ = edge.show();
                        }
                        hidden_for_fs = false;
                    }
                }
            });

            // Automatic smart-avoid loop: caption-button dodge + Alt/outside-drag click-through
            let app_avoid = handle.clone();
            let st_avoid = Arc::clone(&state_for_setup);
            tauri::async_runtime::spawn(async move {
                let mut drag_started_outside = false;
                let mut auto_avoid_on = false;
                let mut dodged_from: Option<(i32, i32)> = None;
                let mut tick_count: u32 = 0;
                let mut last_cursor: Option<(i32, i32)> = None;
                let mut cursor_idle_ticks: u32 = 0;
                loop {
                    if SHUTDOWN_DONE.load(Ordering::SeqCst) {
                        break;
                    }
                    let (avoid_enabled, ball_enabled) = {
                        let cfg = st_avoid.config.read().unwrap_or_else(|p| p.into_inner());
                        (cfg.stealth.smart_avoid, cfg.show_ball)
                    };
                    if !avoid_enabled || !ball_enabled {
                        if auto_avoid_on {
                            if let Some(ball) = app_avoid.get_webview_window("ball") {
                                crate::platform::set_window_click_through(&ball, false);
                            }
                            let _ = app_avoid.emit(EVENT_BALL_PASSTHROUGH, false);
                            auto_avoid_on = false;
                        }
                        drag_started_outside = false;
                        dodged_from = None;
                        cursor_idle_ticks = 0;
                        tokio::time::sleep(Duration::from_millis(800)).await;
                        continue;
                    }
                    let sleep_ms = if !auto_avoid_on && !drag_started_outside && cursor_idle_ticks >= 12 {
                        220
                    } else {
                        60
                    };
                    tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
                    tick_count = tick_count.wrapping_add(1);
                    let cur = crate::platform::cursor_pos();
                    if cur.is_some() && cur == last_cursor {
                        cursor_idle_ticks = cursor_idle_ticks.saturating_add(1);
                    } else {
                        last_cursor = cur;
                        cursor_idle_ticks = 0;
                    }
                    if let Some(ball) = app_avoid.get_webview_window("ball") {
                        let want = crate::platform::should_auto_avoid_ball(
                            &ball,
                            &mut drag_started_outside,
                        );
                        if want != auto_avoid_on {
                            crate::platform::set_window_click_through(&ball, want);
                            let _ = app_avoid.emit(EVENT_BALL_PASSTHROUGH, want);
                            auto_avoid_on = want;
                            cursor_idle_ticks = 0;
                        }
                        if sleep_ms >= 200 || tick_count % 4 == 0 {
                            crate::platform::auto_dodge_caption_buttons(&ball, &mut dodged_from);
                        }
                    }
                }
            });

            Ok(())
        });

    match builder.build(tauri::generate_context!()) {
        Ok(app) => {
            app.run(move |app_handle, event| match event {
                RunEvent::ExitRequested { api, .. } => {
                    if !SHUTDOWN_DONE.load(Ordering::SeqCst) {
                        api.prevent_exit();
                        request_graceful_exit(app_handle);
                    }
                }
                RunEvent::Exit => {
                    crate::platform::set_keep_awake(false);
                    if !SHUTDOWN_DONE.load(Ordering::SeqCst) {
                        if let Some(st_ref) = app_handle.try_state::<Arc<AppRuntimeState>>() {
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
                    }
                }
                _ => {}
            });
        }
        Err(e) => {
            crate::platform::show_fatal_error(
                "智枢启动失败",
                &format!(
                    "界面运行环境初始化失败，智枢暂时无法打开。\n\n请确认系统已安装微软 WebView2 运行组件，或尝试重启电脑后再试。\n（详情：{}）",
                    e
                ),
            );
        }
    }
}
