use crate::dto::BallMenuState;
use crate::events::{
    emit_ball_progress_owned, emit_ball_state, emit_ball_warn, EVENT_BALL_MENU_OPEN,
    EVENT_WORKSPACE_CHANGED,
};
use crate::state::AppRuntimeState;
use crate::tunnel::TunnelState;
use crate::windows::{open_or_focus_main_panel, show_or_create_window_bg};
use crate::workspace::switch_workspace;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrbDropAction {
    SwitchWorkspace(PathBuf),
    ApplyImageSkin(PathBuf),
    CopyRelativePath(String),
    Unsupported,
}

/// Classifies an OS drag-drop path onto the floating orb (modeled on Tauri 2 Quick-Pill / Pillar):
/// - Folder -> switch active workspace
/// - PNG/JPG/WebP image -> apply custom orb skin
/// - File inside active workspace -> copy workspace-relative path to clipboard
/// - File outside active workspace -> switch active workspace to its parent folder
pub fn classify_orb_drop(path: &Path, active_workspace: Option<&Path>) -> OrbDropAction {
    if path.is_dir() {
        return OrbDropAction::SwitchWorkspace(path.to_path_buf());
    }
    if !path.is_file() {
        return OrbDropAction::Unsupported;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
        return OrbDropAction::ApplyImageSkin(path.to_path_buf());
    }
    if let Some(ws_root) = active_workspace {
        if let (Ok(c_path), Ok(c_root)) = (std::fs::canonicalize(path), std::fs::canonicalize(ws_root)) {
            if let Ok(rel) = c_path.strip_prefix(&c_root) {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                if !rel_str.is_empty() {
                    return OrbDropAction::CopyRelativePath(rel_str);
                }
            }
        }
    }
    if let Some(parent) = path.parent() {
        if parent.is_dir() {
            return OrbDropAction::SwitchWorkspace(parent.to_path_buf());
        }
    }
    OrbDropAction::Unsupported
}

#[cfg(any(windows, test))]
pub(crate) fn encode_utf16_clipboard_no_bom(text: &str) -> Vec<u16> {
    let mut wide: Vec<u16> = Vec::with_capacity(text.len() + 1);
    wide.extend(text.encode_utf16());
    wide.push(0);
    wide
}

pub(crate) fn copy_text_to_clipboard_hidden(text: &str) -> bool {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        const CF_UNICODETEXT: u32 = 13;
        const GMEM_MOVEABLE: u32 = 0x0002;
        #[link(name = "user32")]
        extern "system" {
            fn OpenClipboard(hwnd_new_owner: isize) -> i32;
            fn EmptyClipboard() -> i32;
            fn SetClipboardData(u_format: u32, h_mem: *mut c_void) -> *mut c_void;
            fn CloseClipboard() -> i32;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut c_void;
            fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
            fn GlobalUnlock(h_mem: *mut c_void) -> i32;
            fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
        }

        let wide = encode_utf16_clipboard_no_bom(text);
        let byte_len = wide.len().saturating_mul(std::mem::size_of::<u16>());
        unsafe {
            let mut opened = false;
            for _ in 0..5 {
                if OpenClipboard(0) != 0 {
                    opened = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            if !opened {
                return false;
            }
            if EmptyClipboard() == 0 {
                CloseClipboard();
                return false;
            }
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
            if hmem.is_null() {
                CloseClipboard();
                return false;
            }
            let dst = GlobalLock(hmem) as *mut u16;
            if dst.is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return false;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return false;
            }
            CloseClipboard();
            true
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut child = match Command::new("/usr/bin/pbcopy")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => return false,
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        return child.wait().map(|s| s.success()).unwrap_or(false);
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let _ = text;
        false
    }
}

pub(crate) fn handle_ball_native_drop(app: AppHandle, dropped_path: PathBuf) {
    let Some(state_ref) = app.try_state::<Arc<AppRuntimeState>>() else {
        return;
    };
    let state = Arc::clone(state_ref.inner());
    let active_ws = state
        .config
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .active_workspace
        .clone();

    if dropped_path.is_dir() {
        let app_sw = app.clone();
        tauri::async_runtime::spawn(async move {
            match switch_workspace(state.as_ref(), &dropped_path, false).await {
                Ok(out) if out.switched => {
                    let name = dropped_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("文件夹");
                    let _ = app_sw.emit(EVENT_WORKSPACE_CHANGED, out.workspace_id);
                    emit_ball_state(&app_sw, state.as_ref(), "");
                    emit_ball_progress_owned(
                        &app_sw,
                        format!("已切换文件夹: {}", name),
                        "done",
                        3000,
                    );
                }
                Ok(out) if out.requires_job_confirm => {
                    open_or_focus_main_panel(&app_sw);
                    emit_ball_warn(&app_sw, "有后台任务，请确认", 3000);
                }
                _ => {}
            }
        });
        return;
    }

    if dropped_path.is_file() {
        let name = dropped_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("文件")
            .to_string();
        let ext = dropped_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_image = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp");
        let size_bytes = std::fs::metadata(&dropped_path).map(|m| m.len()).unwrap_or(0);
        let item = crate::hub::DroppedFileItem {
            path: dropped_path.display().to_string(),
            name: name.clone(),
            is_image,
            size_bytes,
            dropped_at_ms: crate::monitor::limits::now_unix_ms(),
        };
        {
            let mut guard = state
                .dropped_files
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            guard.retain(|x| x.path != item.path);
            guard.insert(0, item.clone());
            guard.truncate(10);
        }
        let _ = active_ws;
        if let Some(ball_win) = app.get_webview_window("ball") {
            crate::platform::set_ball_expanded(&ball_win, false);
        }
        let mut payload = build_ball_menu_state(state.as_ref());
        payload.last_dropped_file = Some(item);
        payload.mode_hint = "drop".to_string();
        let p_emit = payload.clone();
        show_or_create_window_bg(
            app.clone(),
            "ball-menu",
            false,
            Some(Box::new(move |app_ready| {
                if let Some(menu_win) = app_ready.get_webview_window("ball-menu") {
                    if let Some(st) = app_ready.try_state::<Arc<AppRuntimeState>>() {
                        st.windows
                            .record_ball_menu_shown(crate::monitor::limits::now_unix_ms());
                    }
                    let ball_win = app_ready.get_webview_window("ball");
                    crate::platform::position_popup_near_ball(
                        &menu_win,
                        ball_win.as_ref(),
                        256.0,
                        226.0,
                    );
                }
                let _ = app_ready.emit(EVENT_BALL_MENU_OPEN, p_emit.clone());
                let app_d = app_ready.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(160)).await;
                    let _ = app_d.emit(EVENT_BALL_MENU_OPEN, p_emit);
                });
            })),
        );
    }
}

pub fn prepare_drop_send_muse(
    state: &AppRuntimeState,
    path_str: &str,
    clipboard_ok: bool,
) -> String {
    let p = path_str.trim();
    let path_obj = Path::new(p);
    let name = path_obj
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("文件")
        .to_string();
    if !p.is_empty() {
        let mut guard = state
            .dropped_files
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let existing = guard.iter().position(|x| x.path == p);
        if let Some(idx) = existing {
            if idx > 0 {
                let item = guard.remove(idx);
                guard.insert(0, item);
            }
        } else if path_obj.is_file() {
            let ext = path_obj
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let is_image = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp");
            let size_bytes = std::fs::metadata(path_obj).map(|m| m.len()).unwrap_or(0);
            guard.insert(
                0,
                crate::hub::DroppedFileItem {
                    path: p.to_string(),
                    name: name.clone(),
                    is_image,
                    size_bytes,
                    dropped_at_ms: crate::monitor::limits::now_unix_ms(),
                },
            );
            guard.truncate(10);
        }
    }
    state.owner_notes.enqueue(
        None,
        format!(
            "用户刚刚拖入了文件「{}」（{}），请调用 get_dropped_files 与 read_dropped_file 查看处理。",
            name, p
        ),
        "note",
        "drop_box",
    );
    if clipboard_ok {
        format!("已备好 {}，已通知云电脑收件箱并复制提示", name)
    } else {
        format!("已入云电脑收件箱并留言通知：{}", name)
    }
}

pub fn build_ball_menu_state_from_tunnel(
    state: &AppRuntimeState,
    ts: &TunnelState,
) -> BallMenuState {
    let phase = ts.phase_name();
    let mcp_port = *state.mcp_port.read().unwrap_or_else(|p| p.into_inner());
    let active_mcp_ep = match ts {
        TunnelState::Online { public_url, .. } => {
            let clean = public_url.trim().trim_end_matches('/');
            if clean.is_empty() {
                None
            } else {
                Some(format!("{}/mcp/{}", clean, state.auth.mcp_token()))
            }
        }
        _ => None,
    };
    let tunnel_running = phase == "Online" && active_mcp_ep.is_some();
    let mon = state.monitor.get_snapshot();
    let lb_rate = state.token_stats.snapshot().rate_tok_per_min.round().max(0.0) as u64;
    let wd_rate = state.task_watchdog.live_rate_tok_per_min();
    let cfg = state.config.read().unwrap_or_else(|p| p.into_inner());
    let today = mon.periods.get("today");
    let last7d_total = mon.periods.get("last7d").map(|p| p.total_tokens).unwrap_or(0);
    let active_7d_days = mon
        .daily_history
        .iter()
        .rev()
        .take(7)
        .filter(|d| d.total_tokens > 0)
        .count()
        .max(1) as u64;
    let avg_7d_tokens = last7d_total / active_7d_days;
    let mut shortcuts = cfg.ball_menu_shortcuts.clone();
    crate::config::migrate_ball_menu_shortcuts(&mut shortcuts);
    let service_lights = crate::hub::build_fast_service_lights(
        &cfg.hub_services,
        tunnel_running,
        mcp_port,
        active_mcp_ep.as_deref(),
    );
    let last_dropped_file = state
        .dropped_files
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .first()
        .cloned();
    BallMenuState {
        tunnel_running,
        tunnel_phase: phase.to_string(),
        kill_switched: state.approval_gate.is_kill_switched(),
        skin: cfg.skin.clone(),
        task_watchdog_enabled: cfg.task_watchdog_enabled,
        daily_budget_amount: cfg.daily_budget_amount,
        daily_budget_currency: cfg.daily_budget_currency.clone(),
        ball_size: cfg.ball_size.clone(),
        today_tokens: today.map(|p| p.total_tokens).unwrap_or(0),
        today_cost_usd: today.map(|p| p.cost_usd).unwrap_or(0.0),
        avg_7d_tokens,
        usd_to_cny: mon.usd_to_cny,
        currency: match cfg.monitor.currency {
            crate::config::CurrencyCode::USD => "USD".to_string(),
            crate::config::CurrencyCode::CNY => "CNY".to_string(),
        },
        live_rate_tok_per_min: lb_rate.max(wd_rate),
        ball_menu_shortcuts: shortcuts,
        service_lights,
        last_dropped_file,
        mode_hint: "home".to_string(),
        appearance: cfg.appearance.clone(),
        theme: cfg.normalized_theme(),
        available_update_version: {
            let upd = state.updater.status();
            if upd.state == crate::updater::UpdateStateKind::Available {
                upd.latest_version
            } else {
                None
            }
        },
    }
}

pub(crate) fn build_ball_menu_state(state: &AppRuntimeState) -> BallMenuState {
    let ts = state.tunnel_manager.state();
    build_ball_menu_state_from_tunnel(state, &ts)
}
