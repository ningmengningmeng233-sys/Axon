use super::app::open_dashboard_window;
use super::{validate_external_http_url, CmdStateExt};
use crate::approval_flow::{
    focus_or_open_approval, release_kill_switch_and_sync, trigger_kill_switch_ui,
};
use crate::ball::{build_ball_menu_state, copy_text_to_clipboard_hidden, prepare_drop_send_muse};
use crate::config::StealthConfig;
use crate::dto::{AppearanceUpdatedPayload, BallMenuState, BallPrefsPayload};
use crate::events::{
    emit_ball_progress_owned, emit_ball_state, emit_ball_warn, EVENT_APPEARANCE_UPDATED,
    EVENT_BALL_CUSTOM_SKIN, EVENT_BALL_DRAG_ENDED, EVENT_BALL_MENU_OPEN, EVENT_BALL_PREFS_UPDATED,
    EVENT_BALL_PROGRESS, EVENT_MONITOR_UPDATED, EVENT_OPEN_SETTINGS,
};
use crate::mcp::tools::BallProgressPayload;
use crate::state::AppRuntimeState;
use crate::tray::{handle_menu_action, trigger_tunnel_toggle_async};
use crate::tunnel::TunnelState;
use crate::windows::{
    apply_surface_appearance, ball_menu_home_height, show_or_create_window_bg, toggle_main_panel,
    BALL_MENU_SHOWN_AT_MS,
};
use crate::AppError;
use base64::Engine as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

#[tauri::command]
pub fn clear_ball_custom_skin(app: AppHandle) {
    let _ = app.emit(EVENT_BALL_CUSTOM_SKIN, "");
}

#[tauri::command]
pub fn set_ball_custom_skin(app: AppHandle, data_url: String) -> Result<(), AppError> {
    let trimmed = data_url.trim();
    if trimmed.is_empty() {
        let _ = app.emit(EVENT_BALL_CUSTOM_SKIN, "");
        return Ok(());
    }
    if !trimmed.starts_with("data:image/") || trimmed.len() > 512_000 {
        return Err(AppError::Config("自定义图片格式无效或体积超过 500KB".into()));
    }
    let _ = app.emit(EVENT_BALL_CUSTOM_SKIN, trimmed);
    Ok(())
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PickedShortcutTarget {
    pub path: String,
    pub label: String,
}

pub async fn pick_shortcut_target(
    app: AppHandle,
    mode: String,
) -> Result<Option<PickedShortcutTarget>, AppError> {
    use tauri_plugin_dialog::DialogExt;
    let is_folder = mode.trim().eq_ignore_ascii_case("folder");
    let app_for_dialog = app.clone();
    let picked = tokio::task::spawn_blocking(move || {
        if is_folder {
            app_for_dialog
                .dialog()
                .file()
                .set_title("选择要快捷打开的文件夹")
                .blocking_pick_folder()
        } else {
            app_for_dialog
                .dialog()
                .file()
                .set_title("选择要快捷打开的软件或文件")
                .add_filter("软件与快捷方式", &["exe", "lnk", "bat", "cmd"])
                .add_filter("所有文件", &["*"])
                .blocking_pick_file()
        }
    })
    .await
    .map_err(|e| AppError::Platform(e.to_string()))?;

    let Some(file_path) = picked else {
        return Ok(None);
    };
    let path_buf = file_path
        .into_path()
        .map_err(|e| AppError::Platform(e.to_string()))?;
    let label = if is_folder {
        path_buf
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("文件夹")
            .to_string()
    } else {
        path_buf
            .file_stem()
            .or_else(|| path_buf.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("应用")
            .to_string()
    };
    let clean_label: String = label.trim().chars().take(14).collect();
    Ok(Some(PickedShortcutTarget {
        path: path_buf.to_string_lossy().to_string(),
        label: if clean_label.is_empty() {
            if is_folder { "文件夹".to_string() } else { "应用".to_string() }
        } else {
            clean_label
        },
    }))
}

#[tauri::command]
pub fn set_ball_stealth_options(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    stealth: StealthConfig,
) -> Result<StealthConfig, AppError> {
    state.update_config(|cfg| {
        cfg.stealth = stealth.clone();
    })?;
    for label in ["ball", "main", "approve", "dashboard", "ball-menu", "edge-dock"] {
        if let Some(w) = app.get_webview_window(label) {
            let _ = state.driver.set_capture_stealth(&w, stealth.capture_stealth);
        }
    }
    emit_ball_state(&app, state.inner(), "");
    Ok(stealth)
}

pub async fn expand_ball_window(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    expanded: bool,
    toggle_panel: Option<bool>,
) -> Result<(), AppError> {
    if toggle_panel.unwrap_or(false) {
        if state.approval_gate.pending_count() > 0 {
            focus_or_open_approval(&app, state.inner());
        } else {
            toggle_main_panel(&app);
        }
        return Ok(());
    }
    if let Some(ball_win) = app.get_webview_window("ball") {
        crate::platform::set_ball_expanded(&ball_win, expanded);
    }
    Ok(())
}

#[tauri::command]
pub fn begin_ball_drag(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
) -> Result<bool, AppError> {
    let Some(ball_win) = app.get_webview_window("ball") else {
        return Ok(false);
    };
    let app_fin = app.clone();
    let st_fin = Arc::clone(state.inner());
    crate::platform::begin_ball_drag(
        &ball_win,
        Box::new(move |was_dragged, final_pos| {
            if was_dragged {
                if let Some((x, y)) = final_pos {
                    let save_x = crate::platform::adjust_ball_pos_for_save(x);
                    if let Err(err) = st_fin.update_config(|cfg| {
                        cfg.ball_position = Some((save_x, y));
                    }) {
                        st_fin.log_vault.emit_log(
                            "WARN",
                            "config",
                            &format!("拖动悬浮球保存位置失败: {}", err),
                        );
                    }
                }
            } else if st_fin.approval_gate.pending_count() > 0 {
                focus_or_open_approval(&app_fin, &st_fin);
            } else {
                toggle_main_panel(&app_fin);
            }
            let _ = app_fin.emit(EVENT_BALL_DRAG_ENDED, was_dragged);
        }),
    )
}

#[tauri::command]
pub fn update_ball_drag(app: AppHandle, dx: i32, dy: i32) -> Result<(), AppError> {
    let Some(ball_win) = app.get_webview_window("ball") else {
        return Ok(());
    };
    crate::platform::update_ball_drag(&ball_win, dx, dy)
}

#[tauri::command]
pub fn end_ball_drag(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
) -> Result<Option<(i32, i32)>, AppError> {
    let Some(ball_win) = app.get_webview_window("ball") else {
        return Ok(None);
    };
    let final_pos = crate::platform::end_ball_drag(&ball_win);
    if let Some((x, y)) = final_pos {
        let save_x = crate::platform::adjust_ball_pos_for_save(x);
        state.update_config(|cfg| {
            cfg.ball_position = Some((save_x, y));
        })?;
    }
    Ok(final_pos)
}

#[tauri::command]
pub fn get_ball_menu_state(state: State<'_, Arc<AppRuntimeState>>) -> BallMenuState {
    build_ball_menu_state(state.inner())
}

#[tauri::command]
pub fn show_ball_context_menu(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
) -> Result<(), AppError> {
    if let Some(ball_win) = app.get_webview_window("ball") {
        crate::platform::set_ball_expanded(&ball_win, false);
    }
    let payload = build_ball_menu_state(state.inner());
    let p_emit = payload.clone();
    show_or_create_window_bg(
        app,
        "ball-menu",
        true,
        Some(Box::new(move |app_ready| {
            let _ = app_ready.emit(EVENT_BALL_MENU_OPEN, p_emit.clone());
            let app_d = app_ready.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(180)).await;
                let _ = app_d.emit(EVENT_BALL_MENU_OPEN, p_emit);
            });
        })),
    );
    Ok(())
}

#[inline(never)]
fn emit_ball_progress(app: &AppHandle, label: &str, kind: &str, ttl_ms: u64) {
    let _ = app.emit(
        EVENT_BALL_PROGRESS,
        BallProgressPayload {
            label: label.to_string(),
            kind: kind.to_string(),
            ttl_ms,
        },
    );
}

#[inline(never)]
fn open_main_settings_tab(app: &AppHandle, tab: &'static str, double_retry: bool) {
    show_or_create_window_bg(
        app.clone(),
        "main",
        false,
        Some(Box::new(move |app_ready| {
            let _ = app_ready.emit(EVENT_OPEN_SETTINGS, tab);
            let app_d = app_ready.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(240)).await;
                let _ = app_d.emit(EVENT_OPEN_SETTINGS, tab);
                if double_retry {
                    tokio::time::sleep(Duration::from_millis(420)).await;
                    let _ = app_d.emit(EVENT_OPEN_SETTINGS, tab);
                }
            });
        })),
    );
}

#[tauri::command]
pub fn run_ball_menu_action(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    action: String,
) -> Result<(), AppError> {
    let act = action.trim();
    let keep_open = act.starts_with("skin_live:")
        || act.starts_with("size:")
        || act.starts_with("menu_mode:");
    if !keep_open {
        if let Some(menu_win) = app.get_webview_window("ball-menu") {
            crate::platform::hide_popup_window(&menu_win);
        }
    }
    if let Some(mode) = act.strip_prefix("menu_mode:") {
        if let Some(menu_win) = app.get_webview_window("ball-menu") {
            BALL_MENU_SHOWN_AT_MS.store(
                crate::monitor::limits::now_unix_ms(),
                Ordering::SeqCst,
            );
            let ball_win = app.get_webview_window("ball");
            let (w, h) = match mode.trim() {
                "skins" => (268.0, 322.0),
                "qr" => (260.0, 328.0),
                "drop" => (256.0, 226.0),
                _ => (256.0, ball_menu_home_height(state.inner())),
            };
            crate::platform::position_popup_near_ball(&menu_win, ball_win.as_ref(), w, h);
        }
        return Ok(());
    }
    if let Some(sz) = act.strip_prefix("size:") {
        let norm = crate::config::normalize_ball_size(sz);
        let prefs = state.update_config(|cfg| {
            cfg.ball_size = norm.clone();
            BallPrefsPayload {
                daily_budget_amount: cfg.daily_budget_amount,
                daily_budget_currency: cfg.daily_budget_currency.clone(),
                task_watchdog_enabled: cfg.task_watchdog_enabled,
                task_watchdog_sound: cfg.task_watchdog_sound,
                ball_opacity: cfg.ball_opacity,
                ball_size: cfg.ball_size.clone(),
            }
        })?;
        if let Some(ball_win) = app.get_webview_window("ball") {
            crate::platform::set_ball_size_tier(&ball_win, &norm);
        }
        let _ = app.emit(EVENT_BALL_PREFS_UPDATED, prefs);
        return Ok(());
    }
    if let Some(skin) = act.strip_prefix("skin_live:") {
        let clean_skin = match skin.trim() {
            "prism" | "bridge" | "plasma" | "galaxy" | "glass" | "caustic" | "light" => {
                skin.trim().to_string()
            }
            _ => "prism".to_string(),
        };
        state.update_config(|cfg| {
            cfg.skin = clean_skin;
        })?;
        let _ = app.emit(EVENT_BALL_CUSTOM_SKIN, "");
        emit_ball_state(&app, state.inner(), "");
        return Ok(());
    }
    match act {
        "open_custom_skin_picker" => open_main_settings_tab(&app, "pick-orb-image", true),
        "open_dashboard" => {
            let _ = open_dashboard_window(app, None, None);
        }
        "open_fingerprint_tab" => {
            let _ = open_dashboard_window(app, Some("fingerprint".to_string()), None);
        }
        "toggle_panel" => toggle_main_panel(&app),
        "toggle_tunnel" => {
            trigger_tunnel_toggle_async(app.clone(), Arc::clone(state.inner()));
        }
        "copy_bridge" => {
            let ts = state.tunnel_manager.state();
            match ts {
                TunnelState::Online { public_url, .. }
                    if !public_url.trim().is_empty() =>
                {
                    let ep = format!(
                        "{}/mcp/{}",
                        public_url.trim().trim_end_matches('/'),
                        state.auth.mcp_token()
                    );
                    let ok = copy_text_to_clipboard_hidden(&ep);
                    emit_ball_progress(
                        &app,
                        if ok { "已复制连接地址" } else { "复制连接地址失败" },
                        if ok { "done" } else { "warn" },
                        2400,
                    );
                }
                TunnelState::Starting
                | TunnelState::Probing { .. }
                | TunnelState::DegradedReconnecting { .. } => {
                    emit_ball_progress(&app, "云电脑正在连接中，请稍候再复制", "warn", 2400);
                }
                _ => {
                    emit_ball_progress(&app, "尚未开始连接", "warn", 2400);
                }
            }
        }
        "toggle_watchdog" => {
            let prefs = state.update_config(|cfg| {
                cfg.task_watchdog_enabled = !cfg.task_watchdog_enabled;
                BallPrefsPayload {
                    daily_budget_amount: cfg.daily_budget_amount,
                    daily_budget_currency: cfg.daily_budget_currency.clone(),
                    task_watchdog_enabled: cfg.task_watchdog_enabled,
                    task_watchdog_sound: cfg.task_watchdog_sound,
                    ball_opacity: cfg.ball_opacity,
                    ball_size: cfg.ball_size.clone(),
                }
            })?;
            let enabled = prefs.task_watchdog_enabled;
            state.task_watchdog.set_enabled(enabled);
            let _ = app.emit(EVENT_BALL_PREFS_UPDATED, prefs);
            emit_ball_progress(
                &app,
                if enabled { "已开启完成提醒" } else { "已关闭完成提醒" },
                "done",
                2200,
            );
        }
        "refresh_stats" => {
            let app_r = app.clone();
            let st_r = Arc::clone(state.inner());
            emit_ball_progress(&app_r, "正在刷新用量…", "read", 1800);
            tauri::async_runtime::spawn(async move {
                let cfg = st_r
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                let lb_stats = st_r.token_stats.snapshot();
                let snap = st_r.monitor.refresh_usage(true, &cfg, &lb_stats).await;
                let _ = app_r.emit(EVENT_MONITOR_UPDATED, &snap);
                emit_ball_progress(&app_r, "已刷新最新用量", "done", 2000);
            });
        }
        "cycle_theme" => {
            const PRESETS: [(&str, &str, &str); 4] = [
                ("warm-carbon", "dark", "暖碳曜石"),
                ("obsidian-prism", "dark", "棱镜深空"),
                ("daylight-crystal", "light", "日光晶透"),
                ("smoked-glass", "dark", "烟雾玻璃"),
            ];
            let (next_theme, next_appearance, label_zh) = state.update_config(|cfg| {
                let cur_idx = PRESETS
                    .iter()
                    .position(|(id, _, _)| id.eq_ignore_ascii_case(&cfg.appearance.theme_preset))
                    .unwrap_or(0);
                let (next_id, next_mode, zh) = PRESETS[(cur_idx + 1) % PRESETS.len()];
                cfg.appearance.theme_preset = next_id.to_string();
                cfg.theme = next_mode.to_string();
                (cfg.normalized_theme(), cfg.appearance.clone(), zh)
            })?;
            for label in ["main", "dashboard", "approve"] {
                if let Some(win) = app.get_webview_window(label) {
                    apply_surface_appearance(&win, state.inner());
                }
            }
            let _ = app.emit(
                EVENT_APPEARANCE_UPDATED,
                AppearanceUpdatedPayload {
                    theme: next_theme,
                    appearance: next_appearance,
                },
            );
            emit_ball_state(&app, state.inner(), "");
            emit_ball_progress(&app, &format!("皮肤：{}", label_zh), "done", 2000);
        }
        "open_settings" => open_main_settings_tab(&app, "general", false),
        "open_menu_editor" => open_main_settings_tab(&app, "ball-menu-editor", true),
        "open_workspace" => {
            let ws_dir = state
                .config
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .active_workspace
                .clone();
            if let Some(dir) = ws_dir.filter(|p| p.exists()) {
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    let _ = std::process::Command::new("explorer.exe")
                        .arg(&dir)
                        .creation_flags(0x08000000)
                        .spawn();
                }
                #[cfg(target_os = "macos")]
                {
                    let _ = std::process::Command::new("/usr/bin/open")
                        .arg(&dir)
                        .spawn();
                }
                emit_ball_progress(&app, "已打开文件夹", "done", 1800);
            } else {
                emit_ball_progress(&app, "请先选择给 AI 的文件夹", "warn", 2200);
            }
        }
        "copy_today_report" => {
            let mon = state.monitor.get_snapshot();
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner()).clone();
            let today = mon.periods.get("today");
            let tok = today.map(|p| p.total_tokens).unwrap_or(0);
            let cost_usd = today.map(|p| p.cost_usd).unwrap_or(0.0);
            let is_cny = matches!(cfg.monitor.currency, crate::config::CurrencyCode::CNY);
            let fx = mon.usd_to_cny.max(1.0);
            let money_str = if is_cny {
                format!("¥{:.2}", cost_usd * fx)
            } else {
                format!("${:.2}", cost_usd)
            };
            let tok_str = if tok >= 1_000_000_000 {
                format!("{:.2}B", tok as f64 / 1e9)
            } else if tok >= 1_000_000 {
                format!("{:.1}M", tok as f64 / 1e6)
            } else if tok >= 1_000 {
                format!("{:.1}K", tok as f64 / 1e3)
            } else {
                format!("{}", tok)
            };
            let top_tool = today
                .and_then(|p| p.clients.first())
                .map(|c| c.label.as_str())
                .unwrap_or("无");
            let report = format!(
                "智枢今日 AI 用量：约 {}（{} 字数单位），常用工具 {}",
                money_str, tok_str, top_tool
            );
            let ok = copy_text_to_clipboard_hidden(&report);
            emit_ball_progress(
                &app,
                if ok { "已复制今日战报" } else { "复制战报失败" },
                if ok { "done" } else { "warn" },
                2200,
            );
        }
        "toggle_currency" => {
            let (next_cur, next_cny) = state.update_config(|cfg| {
                let is_cny = matches!(cfg.monitor.currency, crate::config::CurrencyCode::CNY);
                let cur = if is_cny {
                    crate::config::CurrencyCode::USD
                } else {
                    crate::config::CurrencyCode::CNY
                };
                cfg.monitor.currency = cur;
                (cur, !is_cny)
            })?;
            state.monitor.set_currency(next_cur);
            let snap = state.monitor.get_snapshot();
            let _ = app.emit(EVENT_MONITOR_UPDATED, &snap);
            emit_ball_progress(
                &app,
                if next_cny { "币种：人民币 (¥)" } else { "币种：美元 ($)" },
                "done",
                1800,
            );
        }
        "open_hub_wizard" | "open_hub_services" | "open_hub_qr" => {
            let target_tab = match act {
                "open_hub_services" => "hub-services",
                "open_hub_qr" => "hub-qr",
                _ => "hub-wizard",
            };
            show_or_create_window_bg(
                app.clone(),
                "main",
                false,
                Some(Box::new(move |app_ready| {
                    let _ = app_ready.emit(EVENT_OPEN_SETTINGS, target_tab);
                    let app_d = app_ready.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(260)).await;
                        let _ = app_d.emit(EVENT_OPEN_SETTINGS, target_tab);
                        tokio::time::sleep(Duration::from_millis(480)).await;
                        let _ = app_d.emit(EVENT_OPEN_SETTINGS, target_tab);
                    });
                })),
            );
        }
        "toggle_kill_switch" => {
            if state.approval_gate.is_kill_switched() {
                release_kill_switch_and_sync(state.inner());
                emit_ball_state(&app, state.inner(), "");
                let _ = app.emit(
                    EVENT_BALL_PROGRESS,
                    BallProgressPayload {
                        label: "已恢复云端连接".to_string(),
                        kind: "done".to_string(),
                        ttl_ms: 2200,
                    },
                );
            } else {
                trigger_kill_switch_ui(&app, state.inner());
            }
        }
        "hide_ball" => handle_menu_action(&app, "toggle_ball"),
        "quit" => handle_menu_action(&app, "quit"),
        other => {
            if let Some(light_id) = other.strip_prefix("hub_light:") {
                let lid = light_id.trim();
                if lid == "tailscale" {
                    return run_ball_menu_action(app, state, "open_hub_wizard".to_string());
                }
                if lid == "muse-mcp" {
                    let ts = state.tunnel_manager.state();
                    if ts.phase_name() == "Off" || ts.phase_name() == "Error" {
                        trigger_tunnel_toggle_async(app.clone(), Arc::clone(state.inner()));
                        return Ok(());
                    }
                    return run_ball_menu_action(app, state, "open_hub_wizard".to_string());
                }
                let found_prof = state
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .hub_services
                    .iter()
                    .find(|p| p.id == lid)
                    .cloned();
                if let Some(prof) = found_prof {
                    if prof.kind == "local_http" && !crate::hub::is_local_port_open(prof.port) {
                        let app_s = app.clone();
                        let p_clone = prof.clone();
                        tauri::async_runtime::spawn_blocking(move || {
                            match crate::hub::start_local_service(&p_clone) {
                                Ok(res) => {
                                    let _ = app_s.emit(
                                        EVENT_BALL_PROGRESS,
                                        BallProgressPayload {
                                            label: res.message,
                                            kind: "done".to_string(),
                                            ttl_ms: 2400,
                                        },
                                    );
                                }
                                Err(_) => {
                                    show_or_create_window_bg(
                                        app_s.clone(),
                                        "main",
                                        false,
                                        Some(Box::new(|app_ready| {
                                            let _ = app_ready.emit(EVENT_OPEN_SETTINGS, "hub-services");
                                        })),
                                    );
                                }
                            }
                        });
                        return Ok(());
                    }
                }
                return run_ball_menu_action(app, state, "open_hub_services".to_string());
            }
            if let Some(path_str) = other.strip_prefix("drop_send_muse:") {
                let p = path_str.trim();
                let prompt = format!("请查看并处理我刚拖给智枢的文件：{}", p);
                let ok = copy_text_to_clipboard_hidden(&prompt);
                let label = prepare_drop_send_muse(state.inner(), p, ok);
                let _ = app.emit(
                    EVENT_BALL_PROGRESS,
                    BallProgressPayload {
                        label,
                        kind: "done".to_string(),
                        ttl_ms: 2800,
                    },
                );
                return Ok(());
            }
            if let Some(path_str) = other.strip_prefix("drop_send_cmdc:") {
                let p = path_str.trim();
                let cmd_text = format!("cmdc-pool -p \"请分析并处理文件：{}\"", p);
                let _ = copy_text_to_clipboard_hidden(&cmd_text);
                let parent = Path::new(p).parent().map(Path::to_path_buf);
                let _ = crate::hub::run_cmdc_quick_action("open_terminal", parent.as_deref());
                let _ = app.emit(
                    EVENT_BALL_PROGRESS,
                    BallProgressPayload {
                        label: "已复制 cmdc 指令并打开终端".to_string(),
                        kind: "done".to_string(),
                        ttl_ms: 2600,
                    },
                );
                return Ok(());
            }
            if let Some(path_str) = other.strip_prefix("drop_apply_skin:") {
                let img_path = PathBuf::from(path_str.trim());
                if let Ok(bytes) = std::fs::read(&img_path) {
                    if bytes.len() <= 380_000 {
                        let ext = img_path
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("png")
                            .to_ascii_lowercase();
                        let mime = match ext.as_str() {
                            "jpg" | "jpeg" => "image/jpeg",
                            "webp" => "image/webp",
                            _ => "image/png",
                        };
                        let data_url = format!(
                            "data:{};base64,{}",
                            mime,
                            base64::engine::general_purpose::STANDARD.encode(&bytes)
                        );
                        let _ = app.emit(EVENT_BALL_CUSTOM_SKIN, data_url);
                        let _ = app.emit(
                            EVENT_BALL_PROGRESS,
                            BallProgressPayload {
                                label: "已设为悬浮球皮肤".to_string(),
                                kind: "done".to_string(),
                                ttl_ms: 2200,
                            },
                        );
                    } else {
                        let _ = app.emit(
                            EVENT_BALL_PROGRESS,
                            BallProgressPayload {
                                label: "图片超过 380KB，请先压缩再换肤".to_string(),
                                kind: "warn".to_string(),
                                ttl_ms: 2600,
                            },
                        );
                    }
                }
                return Ok(());
            }
            if let Some(sid) = other.strip_prefix("shortcut:") {
                let found = state
                    .config
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .ball_menu_shortcuts
                    .iter()
                    .find(|it| it.id == sid)
                    .cloned();
                if let Some(item) = found {
                    match item.kind.as_str() {
                        "builtin" => {
                            return run_ball_menu_action(app, state, item.target);
                        }
                        "url" => {
                            match validate_external_http_url(&item.target) {
                                Ok(valid_url) => {
                                    use tauri_plugin_opener::OpenerExt;
                                    let _ = app.opener().open_url(&valid_url, None::<&str>);
                                    let _ = app.emit(
                                        EVENT_BALL_PROGRESS,
                                        BallProgressPayload {
                                            label: format!("已打开 {}", item.label),
                                            kind: "done".to_string(),
                                            ttl_ms: 1800,
                                        },
                                    );
                                }
                                Err(_) => {
                                    emit_ball_warn(
                                        &app,
                                        "无效或不安全的网址，已拦截",
                                        2600,
                                    );
                                }
                            }
                        }
                        "path" => {
                            let p = item.target.trim();
                            let local_ok = !p.is_empty()
                                && !p.starts_with(r"\\")
                                && !p.starts_with("//")
                                && Path::new(p).exists();
                            if local_ok {
                                use tauri_plugin_opener::OpenerExt;
                                let _ = app.opener().open_path(p, None::<&str>);
                                emit_ball_progress_owned(
                                    &app,
                                    format!("已打开 {}", item.label),
                                    "done",
                                    1800,
                                );
                            }
                        }
                        "snippet" => {
                            let ok = copy_text_to_clipboard_hidden(&item.target);
                            emit_ball_progress_owned(
                                &app,
                                if ok {
                                    format!("已复制 {}", item.label)
                                } else {
                                    "复制失败".to_string()
                                },
                                if ok { "done" } else { "warn" },
                                2000,
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    Ok(())
}
