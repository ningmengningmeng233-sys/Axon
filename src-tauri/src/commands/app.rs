use super::{spawn_blocking_ipc, validate_external_http_url};
use crate::ball::copy_text_to_clipboard_hidden;
use crate::config::{
    generate_mcp_token_192bit, AppearancePatch, BackgroundImagePayload, WindowBehavior,
    WorkspaceSafetyPolicy,
};
use crate::dto::{
    AppStateSnapshot, AppearanceUpdatedPayload, AwayReadinessEnv, BallPrefsPayload,
    DashboardTabPayload, LegacyImportApplyOutcome, OAuthPairingStartResponse, SaveSettingsPayload,
    UpdateStatusDto,
};
use crate::events::{
    emit_ball_state, emit_tunnel_lifecycle, sync_keep_awake, EVENT_APPEARANCE_UPDATED,
    EVENT_BALL_CUSTOM_SKIN, EVENT_BALL_PREFS_UPDATED, EVENT_BALL_VISIBILITY, EVENT_DASHBOARD_TAB,
    EVENT_LOCALE_CHANGED, EVENT_REMOTE_CONFIG_UPDATED, EVENT_UPDATE_STATUS,
    EVENT_WORKSPACE_CHANGED,
};
use crate::mcp::tools::McpToolsPolicy;
use crate::state::{now_unix_secs, AppRuntimeState};
use crate::tunnel::TunnelState;
use crate::windows::{
    apply_surface_appearance, open_or_focus_main_panel, request_dashboard_close_or_hide,
    request_graceful_exit, show_or_create_window_bg,
};
use crate::AppError;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

pub fn get_app_state(state: State<'_, Arc<AppRuntimeState>>) -> AppStateSnapshot {
    state.snapshot()
}

pub fn save_settings(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    payload: SaveSettingsPayload,
) -> Result<AppStateSnapshot, AppError> {
    let SaveSettingsPayload {
        tunnel_kind,
        proxy_mode,
        port,
        auto_approve_readonly_cmds,
        auto_approve_normal_writes,
        skin,
        theme,
        ngrok_domain,
        custom_tunnel_url,
        custom_tunnel_kind,
        custom_tunnel_bin,
        custom_tunnel_server,
        custom_tunnel_config,
        cf_named_tunnel,
        cloudflare_protocol,
        auto_connect,
        show_ball,
        daily_budget_amount,
        daily_budget_currency,
        task_watchdog_enabled,
        task_watchdog_sound,
        ball_opacity,
        ball_size,
        ball_menu_shortcuts,
        ngrok_authtoken,
        cloudflare_token,
        custom_token,
        keep_awake_on_tunnel,
        lan_gate_pin,
        pinky_bridge_enabled,
        onboarding_profile,
        update_policy,
        ui_locale,
    } = payload;

    let active_ws_snap = state.active_workspace();
    let ws_id = active_ws_snap.workspace_id.clone();
    let ro = active_ws_snap.read_only;

    struct SaveSettingsEffects {
        tunnel_kind_changed: bool,
        skin_changed: bool,
        theme_dark_opt: Option<bool>,
        proxy_mode_updated: Option<crate::config::ProxyMode>,
        pinky_bridge_updated: Option<bool>,
        show_ball_updated: Option<bool>,
        task_watchdog_enabled: Option<bool>,
        task_watchdog_sound: Option<bool>,
        ball_size_updated: Option<String>,
        locale_changed: Option<String>,
        prefs_payload: Option<BallPrefsPayload>,
        ws_policy: WorkspaceSafetyPolicy,
        all_policies: HashMap<String, WorkspaceSafetyPolicy>,
    }

    let effects = state.update_config(|cfg| {
        let mut tunnel_kind_changed = false;
        let mut skin_changed = false;
        let mut theme_dark_opt: Option<bool> = None;
        let mut proxy_mode_updated = None;
        let mut pinky_bridge_updated = None;
        let mut show_ball_updated = None;
        let mut wd_enabled_updated = None;
        let mut wd_sound_updated = None;
        let mut ball_size_updated = None;
        let mut locale_changed = None;

        if let Some(k) = tunnel_kind {
            if cfg.tunnel_kind != k {
                tunnel_kind_changed = true;
            }
            cfg.tunnel_kind = k;
        }
        if let Some(pm) = proxy_mode {
            cfg.proxy_mode = pm.clone();
            proxy_mode_updated = Some(pm);
        }
        if let Some(ka) = keep_awake_on_tunnel {
            cfg.keep_awake_on_tunnel = ka;
        }
        if let Some(pin) = lan_gate_pin {
            let t = pin.trim().chars().take(12).collect::<String>();
            cfg.lan_gate_pin = if t.is_empty() { None } else { Some(t) };
        }
        if let Some(p) = port {
            cfg.port = p;
        }
        if let Some(v) = auto_approve_readonly_cmds {
            cfg.auto_approve_readonly_cmds = v;
        }
        if let Some(v) = auto_approve_normal_writes {
            cfg.auto_approve_normal_writes = v;
        }
        if let Some(s) = skin {
            cfg.skin = s;
            skin_changed = true;
        }
        if let Some(t) = theme {
            let norm = t.trim().to_ascii_lowercase();
            if norm == "light" || norm == "dark" || norm == "obsidian" {
                theme_dark_opt = Some(norm != "light");
                cfg.theme = norm;
            }
        }
        if let Some(dom) = ngrok_domain {
            cfg.ngrok_domain = crate::tunnel::ngrok_native::normalize_ngrok_domain(&dom);
        }
        if let Some(u) = custom_tunnel_url {
            let t = u.trim().to_string();
            cfg.custom_tunnel_url = if t.is_empty() { None } else { Some(t) };
        }
        if let Some(k) = custom_tunnel_kind {
            let t = k.trim().to_string();
            cfg.custom_tunnel_kind = if t.is_empty() { None } else { Some(t) };
        }
        if let Some(b) = custom_tunnel_bin {
            let t = b.to_string_lossy().trim().to_string();
            cfg.custom_tunnel_bin = if t.is_empty() { None } else { Some(PathBuf::from(t)) };
        }
        if let Some(s) = custom_tunnel_server {
            let t = s.trim().to_string();
            cfg.custom_tunnel_server = if t.is_empty() { None } else { Some(t) };
        }
        if let Some(c) = custom_tunnel_config {
            let t = c.to_string_lossy().trim().to_string();
            cfg.custom_tunnel_config = if t.is_empty() { None } else { Some(PathBuf::from(t)) };
        }
        if let Some(v) = cf_named_tunnel {
            cfg.cf_named_tunnel = v;
        }
        if let Some(proto) = cloudflare_protocol {
            let norm = crate::config::model::normalize_cloudflare_protocol(Some(&proto));
            cfg.cloudflare_protocol = if norm == "http2" {
                Some("http2".to_string())
            } else {
                None
            };
        }
        if let Some(v) = auto_connect {
            cfg.auto_connect = v;
        }
        if let Some(v) = pinky_bridge_enabled {
            cfg.pinky_bridge_enabled = v;
            pinky_bridge_updated = Some(v);
        }
        if let Some(prof) = onboarding_profile {
            let trimmed = prof.trim();
            if trimmed.is_empty() {
                cfg.onboarding_profile = None;
            } else if let Some(valid) =
                crate::config::model::normalize_onboarding_profile(trimmed)
            {
                cfg.onboarding_profile = Some(valid);
            }
        }
        if let Some(pol) = update_policy {
            cfg.update_policy = pol;
        }
        if let Some(loc) = ui_locale {
            let norm = crate::config::model::normalize_ui_locale(&loc);
            if cfg.ui_locale != norm {
                cfg.ui_locale = norm.clone();
                locale_changed = Some(norm);
            }
        }
        if let Some(v) = show_ball {
            cfg.show_ball = v;
            show_ball_updated = Some(v);
        }
        let mut prefs_dirty = false;
        if let Some(v) = daily_budget_amount {
            cfg.daily_budget_amount = v.min(1_000_000);
            prefs_dirty = true;
        }
        if let Some(cur) = daily_budget_currency {
            let c = cur.trim().to_ascii_uppercase();
            if c == "CNY" || c == "USD" {
                cfg.daily_budget_currency = c;
                prefs_dirty = true;
            }
        }
        if let Some(v) = task_watchdog_enabled {
            cfg.task_watchdog_enabled = v;
            wd_enabled_updated = Some(v);
            prefs_dirty = true;
        }
        if let Some(v) = task_watchdog_sound {
            cfg.task_watchdog_sound = v;
            wd_sound_updated = Some(v);
            prefs_dirty = true;
        }
        if let Some(v) = ball_opacity {
            cfg.ball_opacity = v.clamp(25, 100);
            prefs_dirty = true;
        }
        if let Some(sz) = ball_size {
            let norm = crate::config::normalize_ball_size(&sz);
            cfg.ball_size = norm.clone();
            ball_size_updated = Some(norm);
            prefs_dirty = true;
        }
        if let Some(items) = ball_menu_shortcuts {
            let mut cleaned: Vec<crate::config::BallMenuShortcut> = items
                .into_iter()
                .filter_map(|mut it| {
                    it.id = it.id.trim().chars().take(32).collect();
                    it.label = it.label.trim().chars().take(18).collect();
                    it.kind = it.kind.trim().to_ascii_lowercase();
                    it.target = it.target.trim().chars().take(512).collect();
                    if it.id.is_empty()
                        || it.label.is_empty()
                        || it.target.is_empty()
                        || !matches!(it.kind.as_str(), "builtin" | "url" | "path" | "snippet")
                    {
                        return None;
                    }
                    Some(it)
                })
                .take(6)
                .collect();
            crate::config::migrate_ball_menu_shortcuts(&mut cleaned);
            cfg.ball_menu_shortcuts = cleaned;
        }
        let prefs_payload = prefs_dirty.then(|| BallPrefsPayload {
            daily_budget_amount: cfg.daily_budget_amount,
            daily_budget_currency: cfg.daily_budget_currency.clone(),
            task_watchdog_enabled: cfg.task_watchdog_enabled,
            task_watchdog_sound: cfg.task_watchdog_sound,
            ball_opacity: cfg.ball_opacity,
            ball_size: cfg.ball_size.clone(),
        });
        let mut ws_policy = cfg.policy_for_workspace(&ws_id);
        ws_policy.read_only = ro;
        ws_policy.auto_approve_readonly_cmds = cfg.auto_approve_readonly_cmds;
        ws_policy.auto_approve_normal_writes = cfg.auto_approve_normal_writes;
        cfg.set_workspace_policy(&ws_id, ws_policy.clone());
        let all_policies = cfg.workspace_policies.clone();
        SaveSettingsEffects {
            tunnel_kind_changed,
            skin_changed,
            theme_dark_opt,
            proxy_mode_updated,
            pinky_bridge_updated,
            show_ball_updated,
            task_watchdog_enabled: wd_enabled_updated,
            task_watchdog_sound: wd_sound_updated,
            ball_size_updated,
            locale_changed,
            prefs_payload,
            ws_policy,
            all_policies,
        }
    })?;

    if let Some(pm) = effects.proxy_mode_updated {
        state.tunnel_manager.set_proxy_mode(pm);
    }
    if let Some(v) = effects.pinky_bridge_updated {
        state.pinky_proxy.set_enabled(v);
    }
    if let Some(v) = effects.show_ball_updated {
        if let Some(ball_win) = app.get_webview_window("ball") {
            if v {
                let _ = ball_win.show();
            } else {
                let _ = ball_win.hide();
            }
        }
        let _ = app.emit(EVENT_BALL_VISIBILITY, v);
    }
    if let Some(v) = effects.task_watchdog_enabled {
        state.task_watchdog.set_enabled(v);
    }
    if let Some(v) = effects.task_watchdog_sound {
        state.task_watchdog.set_sound(v);
    }
    if let Some(norm) = effects.ball_size_updated {
        if let Some(ball_win) = app.get_webview_window("ball") {
            crate::platform::set_ball_size_tier(&ball_win, &norm);
        }
    }
    if let Some(prefs) = effects.prefs_payload {
        let _ = app.emit(EVENT_BALL_PREFS_UPDATED, prefs);
    }
    if let Some(ref new_locale) = effects.locale_changed {
        let parsed = crate::i18n::parse_locale(new_locale);
        let live_tunnel = state.tunnel_manager.state();
        crate::i18n::set_current_locale(parsed);
        crate::bootstrap::menu::refresh_system_tray_locale(&app, parsed, &live_tunnel);
        crate::bootstrap::menu::refresh_window_titles_locale(&app, parsed);
        let _ = app.emit(EVENT_LOCALE_CHANGED, new_locale);
    }
    state
        .approval_gate
        .sync_workspace_policies(&effects.all_policies);
    state.mcp_service.update_policy(McpToolsPolicy {
        auto_approve_readonly_cmds: effects.ws_policy.auto_approve_readonly_cmds,
        auto_approve_normal_writes: effects.ws_policy.auto_approve_normal_writes,
    });

    let mut secrets_changed = false;
    {
        let mut sec = state.secrets.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(tok) = ngrok_authtoken.filter(|s| !s.trim().is_empty()) {
            sec.ngrok_authtoken = Some(tok);
            secrets_changed = true;
        }
        if let Some(tok) = cloudflare_token.filter(|s| !s.trim().is_empty()) {
            sec.cloudflare_token = Some(tok);
            secrets_changed = true;
        }
        if let Some(tok) = custom_token.filter(|s| !s.trim().is_empty()) {
            sec.custom_token = Some(tok);
            secrets_changed = true;
        }
    }

    if effects.tunnel_kind_changed {
        let app_cb = app.clone();
        let state_cb = Arc::clone(state.inner());
        let cb = Arc::new(move |ts: &TunnelState| {
            emit_tunnel_lifecycle(&app_cb, &state_cb, ts);
        });
        state.tunnel_manager.clear_error_state(Some(cb));
    }
    if effects.skin_changed {
        let _ = app.emit(EVENT_BALL_CUSTOM_SKIN, "");
    }
    if let Some(_is_dark) = effects.theme_dark_opt {
        for label in ["main", "approve", "dashboard"] {
            if let Some(win) = app.get_webview_window(label) {
                apply_surface_appearance(&win, state.inner());
            }
        }
        let (theme, appearance) = {
            let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
            (cfg.normalized_theme(), cfg.appearance.clone())
        };
        let _ = app.emit(
            EVENT_APPEARANCE_UPDATED,
            AppearanceUpdatedPayload { theme, appearance },
        );
    }

    sync_keep_awake(state.inner());
    if secrets_changed {
        state.persist_secrets()?;
    }
    emit_ball_state(&app, state.inner(), "");
    Ok(state.snapshot())
}

pub fn start_oauth_pairing(
    state: State<'_, Arc<AppRuntimeState>>,
    ttl_secs: Option<u64>,
) -> OAuthPairingStartResponse {
    let ttl = ttl_secs.unwrap_or(300).clamp(30, 600);
    let pin = state.auth.oauth().start_pairing_window(ttl);
    OAuthPairingStartResponse {
        pin,
        expires_in_secs: ttl,
    }
}

pub fn revoke_oauth_client(
    state: State<'_, Arc<AppRuntimeState>>,
    client_id: String,
) -> bool {
    state.auth.oauth().revoke_client(&client_id)
}

pub fn show_main_panel(app: AppHandle) {
    open_or_focus_main_panel(&app);
}

pub async fn apply_legacy_import(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    legacy_path: Option<String>,
) -> Result<LegacyImportApplyOutcome, AppError> {
    let path = if let Some(p) = legacy_path.filter(|s| !s.trim().is_empty()) {
        PathBuf::from(p)
    } else {
        dirs::config_dir()
            .ok_or_else(|| AppError::Config("cannot locate roaming config dir".into()))?
            .join("LingoBall")
            .join("config.json")
    };
    let loaded = crate::config::read_legacy_config_for_apply(&path)?;

    let mut workspace_applied = false;
    if let Some(ref ws) = loaded.preview.workspace {
        if ws.is_dir() {
            if let Ok(out) =
                crate::workspace::switch_workspace_async(Arc::clone(&state), ws.clone(), false)
                    .await
            {
                workspace_applied = out.switched;
            }
        }
    }

    let tunnel_applied = state.update_config(|cfg| {
        let mut applied = false;
        if let Some(kind) = loaded.preview.tunnel_kind {
            cfg.tunnel_kind = kind;
            applied = true;
        }
        if let Some(ref dom) = loaded.preview.ngrok_domain {
            cfg.ngrok_domain = Some(dom.clone());
            applied = true;
        }
        if let Some(ref skin) = loaded.preview.skin {
            if matches!(skin.as_str(), "prism" | "bridge" | "plasma" | "galaxy" | "glass" | "caustic" | "light") {
                cfg.skin = skin.clone();
            }
        }
        applied
    })?;

    let mut secrets_imported = false;
    {
        let mut sec = state.secrets.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(tok) = loaded.ngrok_authtoken {
            sec.ngrok_authtoken = Some(tok);
            secrets_imported = true;
        }
        if let Some(tok) = loaded.cloudflare_token {
            sec.cloudflare_token = Some(tok);
            secrets_imported = true;
        }
    }
    if secrets_imported {
        state.persist_secrets()?;
    }

    emit_ball_state(&app, &state, "");
    if workspace_applied {
        let _ = app.emit(EVENT_WORKSPACE_CHANGED, state.active_workspace_id());
    }
    Ok(LegacyImportApplyOutcome {
        preview: loaded.preview,
        workspace_applied,
        tunnel_applied,
        secrets_imported,
        snapshot: state.snapshot(),
    })
}

pub fn reset_mcp_token(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
) -> Result<AppStateSnapshot, AppError> {
    let new_token = generate_mcp_token_192bit();
    state.auth.rotate_mcp_token(new_token.clone());
    {
        let mut sec = state.secrets.lock().unwrap_or_else(|p| p.into_inner());
        sec.mcp_token = new_token;
    }
    state.persist_secrets()?;
    state
        .log_vault
        .emit_log("WARN", "auth", "MCP access token rotated by user");
    emit_ball_state(&app, state.inner(), "");
    Ok(state.snapshot())
}

pub fn get_autostart(app: AppHandle) -> bool {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().unwrap_or(false)
}

pub fn set_autostart(app: AppHandle, enabled: bool) -> Result<bool, AppError> {
    use tauri_plugin_autostart::ManagerExt;
    let mgr = app.autolaunch();
    if enabled {
        mgr.enable().map_err(|e| AppError::Platform(e.to_string()))?;
    } else {
        mgr.disable().map_err(|e| AppError::Platform(e.to_string()))?;
    }
    Ok(mgr.is_enabled().unwrap_or(enabled))
}

pub fn quit_app(app: AppHandle) {
    request_graceful_exit(&app);
}

// === Axon 用量监控与面板扩展命令 ===

pub fn set_window_behavior(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    behavior: WindowBehavior,
) -> Result<AppStateSnapshot, AppError> {
    state.update_config(|cfg| {
        cfg.window_behavior = behavior;
    })?;
    if let Some(main_win) = app.get_webview_window("main") {
        crate::platform::apply_window_behavior(&main_win, behavior)?;
    }
    Ok(state.snapshot())
}

pub fn update_appearance(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    appearance: AppearancePatch,
) -> Result<AppStateSnapshot, AppError> {
    let (theme, updated_appearance) = state.update_config(|cfg| {
        cfg.apply_appearance_patch(appearance);
        (cfg.normalized_theme(), cfg.appearance.clone())
    })?;
    let ui_zoom = updated_appearance.ui_zoom;

    for label in ["main", "dashboard", "approve"] {
        if let Some(win) = app.get_webview_window(label) {
            apply_surface_appearance(&win, state.inner());
            crate::platform::apply_ui_zoom(&win, ui_zoom.clamp(75, 150) as u8);
        }
    }
    let _ = app.emit(
        EVENT_APPEARANCE_UPDATED,
        AppearanceUpdatedPayload {
            theme,
            appearance: updated_appearance,
        },
    );
    Ok(state.snapshot())
}

pub fn set_toggle_shortcut(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    shortcut: String,
) -> Result<AppStateSnapshot, AppError> {
    use std::str::FromStr;
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

    let trimmed = shortcut.trim().to_string();
    let (prev_shortcut, kill_shortcut) = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        (
            cfg.toggle_panel_shortcut.clone(),
            cfg.kill_switch_shortcut.clone(),
        )
    };

    if !trimmed.is_empty() {
        let parsed = Shortcut::from_str(&trimmed).map_err(|_| {
            AppError::Config(format!(
                "快捷键「{}」格式无效，请使用类似 Alt+Space 或 Ctrl+Shift+L 的组合",
                trimmed
            ))
        })?;
        if let Ok(kill_parsed) = Shortcut::from_str(&kill_shortcut) {
            if parsed == kill_parsed {
                return Err(AppError::Config(
                    "呼出面板快捷键不能与立刻断开快捷键相同".into(),
                ));
            }
        }
    }

    let gs = app.global_shortcut();
    if !prev_shortcut.trim().is_empty() && prev_shortcut != kill_shortcut {
        let _ = gs.unregister(prev_shortcut.as_str());
    }

    if !trimmed.is_empty() {
        if let Err(e) = gs.register(trimmed.as_str()) {
            // Roll back previous shortcut on conflict
            if !prev_shortcut.trim().is_empty() && prev_shortcut != kill_shortcut {
                let _ = gs.register(prev_shortcut.as_str());
            }
            return Err(AppError::Platform(format!(
                "快捷键「{}」可能已被其他程序占用，注册失败：{}",
                trimmed, e
            )));
        }
    }

    state.update_config(|cfg| {
        cfg.toggle_panel_shortcut = trimmed;
    })?;
    Ok(state.snapshot())
}

pub fn set_edge_dock(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    enabled: bool,
    side: Option<String>,
) -> Result<AppStateSnapshot, AppError> {
    let final_side = state.update_config(|cfg| {
        cfg.edge_dock_enabled = enabled;
        if let Some(s) = side {
            if s.eq_ignore_ascii_case("left") {
                cfg.edge_dock_side = "left".to_string();
            } else if s.eq_ignore_ascii_case("right") {
                cfg.edge_dock_side = "right".to_string();
            }
        }
        cfg.edge_dock_side.clone()
    })?;

    if enabled {
        show_or_create_window_bg(app.clone(), "edge-dock", false, None);
        if let Some(win) = app.get_webview_window("edge-dock") {
            crate::platform::position_edge_dock_window(&win, &final_side);
            let _ = win.show();
        }
    } else if let Some(win) = app.get_webview_window("edge-dock") {
        let _ = win.hide();
    }
    let _ = app.emit(EVENT_WORKSPACE_CHANGED, state.active_workspace_id());
    Ok(state.snapshot())
}

pub fn open_dashboard_window(
    app: AppHandle,
    initial_tab: Option<String>,
    model_hint: Option<String>,
) -> Result<(), AppError> {
    let tab = initial_tab
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| {
            matches!(
                t.as_str(),
                "overview" | "trends" | "clients" | "projects" | "fingerprint" | "sessions"
            ) || (cfg!(feature = "agent-rules") && t == "rules")
        });
    let clean_model = model_hint
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());
    let after_ready: Option<Box<dyn FnOnce(&AppHandle) + Send>> = tab.map(|t| {
        let b: Box<dyn FnOnce(&AppHandle) + Send> = Box::new(move |app_ready| {
            let payload = DashboardTabPayload {
                tab: t.clone(),
                model_hint: clean_model.clone(),
            };
            let _ = app_ready.emit(EVENT_DASHBOARD_TAB, payload.clone());
            let app_d = app_ready.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(240)).await;
                let _ = app_d.emit(EVENT_DASHBOARD_TAB, payload.clone());
                tokio::time::sleep(Duration::from_millis(480)).await;
                let _ = app_d.emit(EVENT_DASHBOARD_TAB, payload);
            });
        });
        b
    });
    show_or_create_window_bg(app, "dashboard", false, after_ready);
    Ok(())
}

pub fn close_dashboard_window(app: AppHandle) -> Result<(), AppError> {
    if let Some(win) = app.get_webview_window("dashboard") {
        request_dashboard_close_or_hide(&app, &win);
    }
    Ok(())
}

pub fn copy_text_clipboard(text: String) -> Result<bool, AppError> {
    Ok(copy_text_to_clipboard_hidden(&text))
}

pub async fn open_external_url(app: AppHandle, url: String) -> Result<(), AppError> {
    let safe_url = validate_external_http_url(&url)?;
    spawn_blocking_ipc(move || {
        use tauri_plugin_opener::OpenerExt;
        app.opener()
            .open_url(&safe_url, None::<&str>)
            .map_err(|e| AppError::Io(e.to_string()))
    })
    .await
}

pub async fn copy_portable_to_desktop_cmd(
    state: Arc<AppRuntimeState>,
) -> Result<String, AppError> {
    spawn_blocking_ipc(move || {
        let data_root = state.paths.as_ref().map(|p| p.root.as_path());
        crate::diagnostics::copy_portable_to_desktop(data_root)
    })
    .await
}

pub async fn check_app_update_cmd(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
) -> Result<crate::diagnostics::ReleaseCheckResult, AppError> {
    let mode = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .proxy_mode
        .clone();
    let updated = state
        .remote_config
        .refresh(&mode, Some(&state.log_vault))
        .await;
    let snap = state.remote_config.snapshot();
    if updated {
        let _ = app.emit(EVENT_REMOTE_CONFIG_UPDATED, &snap);
    }
    Ok(crate::diagnostics::release_check_from_remote_snapshot(&snap))
}

pub fn get_update_status(state: State<'_, Arc<AppRuntimeState>>) -> UpdateStatusDto {
    state.updater.status()
}

pub async fn check_app_update(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
    manual: Option<bool>,
) -> Result<UpdateStatusDto, AppError> {
    let is_manual = manual.unwrap_or(false);
    let (proxy_mode, policy) = {
        let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
        (cfg.proxy_mode.clone(), cfg.update_policy)
    };
    if !is_manual && policy == crate::config::model::UpdatePolicy::Off {
        return Ok(state.updater.status());
    }
    let app_emit = app.clone();
    let res = state
        .updater
        .check_for_update(is_manual, &proxy_mode, Some(&state.log_vault), move |st| {
            let _ = app_emit.emit(EVENT_UPDATE_STATUS, st);
        })
        .await;
    if let Ok(ref st) = res {
        if st.state == crate::updater::UpdateStateKind::Available {
            let ts = state.tunnel_manager.state();
            crate::bootstrap::menu::refresh_tray_update_hint(
                &app,
                &ts,
                st.latest_version.as_deref(),
            );
        }
    }
    res
}

pub async fn apply_app_update(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
) -> Result<UpdateStatusDto, AppError> {
    let proxy_mode = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .proxy_mode
        .clone();
    let app_emit = app.clone();
    let status = state
        .updater
        .download_verify_and_swap(&proxy_mode, Some(&state.log_vault), move |st| {
            let _ = app_emit.emit(EVENT_UPDATE_STATUS, st);
        })
        .await?;

    if status.state != crate::updater::UpdateStateKind::Ready {
        return Ok(status);
    }

    if let Err(spawn_err) = state.updater.spawn_relaunch_process() {
        let rb_status = state
            .updater
            .rollback_after_relaunch_failure(&spawn_err, Some(&state.log_vault));
        let _ = app.emit(EVENT_UPDATE_STATUS, &rb_status);
        return Err(AppError::Platform(
            rb_status
                .error
                .unwrap_or_else(|| format!("启动新版失败，已自动回滚旧版: {}", spawn_err)),
        ));
    }

    let app_exit = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(180)).await;
        request_graceful_exit(&app_exit);
    });
    Ok(status)
}

pub fn get_remote_config_state(
    state: State<'_, Arc<AppRuntimeState>>,
) -> crate::remote_config::RemoteConfigStateSnapshot {
    state.remote_config.snapshot()
}

pub async fn refresh_remote_config(
    app: AppHandle,
    state: Arc<AppRuntimeState>,
) -> Result<crate::remote_config::RemoteConfigStateSnapshot, AppError> {
    let mode = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .proxy_mode
        .clone();
    let updated = state
        .remote_config
        .refresh(&mode, Some(&state.log_vault))
        .await;
    let snap = state.remote_config.snapshot();
    if updated {
        let _ = app.emit(EVENT_REMOTE_CONFIG_UPDATED, &snap);
    }
    Ok(snap)
}

pub fn get_background_image(
    state: State<'_, Arc<AppRuntimeState>>,
) -> Result<Option<BackgroundImagePayload>, AppError> {
    let Some(ref paths) = state.paths else {
        return Ok(None);
    };
    let rev = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .appearance
        .background_image_rev
        .clone();
    if rev.is_none() {
        return Ok(None);
    }
    crate::config::read_background_image_payload(paths, rev.as_deref())
}

pub fn set_background_image(
    app: AppHandle,
    state: State<'_, Arc<AppRuntimeState>>,
    data_url: Option<String>,
) -> Result<AppStateSnapshot, AppError> {
    let Some(ref paths) = state.paths else {
        return Err(AppError::State("当前运行模式不支持持久化背景图".into()));
    };
    let trimmed_opt = data_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let next_rev = if let Some(raw) = trimmed_opt {
        let (bytes, _mime) = crate::config::decode_and_validate_bg_data_url(raw)?;
        crate::config::atomic_write_bytes(&paths.background_image_file(), &bytes)?;
        Some(crate::config::make_bg_rev(&bytes))
    } else {
        let _ = std::fs::remove_file(paths.background_image_file());
        None
    };

    let (theme, updated_appearance) = state.update_config(|cfg| {
        cfg.appearance.background_image_rev = next_rev;
        (cfg.normalized_theme(), cfg.appearance.clone())
    })?;
    let snap = state.snapshot();

    for label in ["main", "dashboard", "approve"] {
        if let Some(win) = app.get_webview_window(label) {
            apply_surface_appearance(&win, state.inner());
        }
    }
    let _ = app.emit(
        EVENT_APPEARANCE_UPDATED,
        AppearanceUpdatedPayload {
            theme,
            appearance: updated_appearance,
        },
    );
    Ok(snap)
}

pub async fn get_away_readiness_env(
    state: Arc<AppRuntimeState>,
) -> Result<AwayReadinessEnv, AppError> {
    let clients = state.auth.oauth().list_clients();
    let now = now_unix_secs();
    let oauth_client_count = clients.len();
    let oauth_min_remaining_days = clients
        .iter()
        .map(|c| (c.expires_at_unix.saturating_sub(now) / 86_400) as i64)
        .min();

    let (ac_sleep_timeout_mins, power_plan_name) = tokio::task::spawn_blocking(|| {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let mut ac_mins: Option<u32> = None;
            if let Ok(out) = std::process::Command::new("powercfg")
                .args(["/QUERY", "SCHEME_CURRENT", "SUB_SLEEP", "STANDBYIDLE"])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
            {
                if out.status.success() {
                    let text = String::from_utf8_lossy(&out.stdout);
                    for line in text.lines() {
                        if line.contains("AC") {
                            if let Some(idx) = line.rfind("0x") {
                                let hex_part = line[idx + 2..].trim();
                                if let Ok(secs) = u32::from_str_radix(hex_part, 16) {
                                    ac_mins = Some(secs / 60);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            let mut plan_name: Option<String> = None;
            if let Ok(out) = std::process::Command::new("powercfg")
                .args(["/GETACTIVESCHEME"])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
            {
                if out.status.success() {
                    let text = String::from_utf8_lossy(&out.stdout);
                    if let (Some(open), Some(close)) = (text.rfind('('), text.rfind(')')) {
                        if close > open + 1 {
                            let name = text[open + 1..close].trim();
                            if !name.is_empty() {
                                plan_name = Some(name.to_string());
                            }
                        }
                    }
                }
            }
            (ac_mins, plan_name)
        }
        #[cfg(not(windows))]
        {
            (None::<u32>, None::<String>)
        }
    })
    .await
    .unwrap_or((None, None));

    Ok(AwayReadinessEnv {
        platform: std::env::consts::OS.to_string(),
        ac_sleep_timeout_mins,
        power_plan_name,
        oauth_min_remaining_days,
        oauth_client_count,
        can_disable_ac_sleep: cfg!(windows),
    })
}
