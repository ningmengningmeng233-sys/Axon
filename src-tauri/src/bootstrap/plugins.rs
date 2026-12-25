use crate::approval_flow::trigger_kill_switch_ui;
use crate::state::AppRuntimeState;
use crate::windows::{open_or_focus_main_panel, toggle_main_panel};
use std::str::FromStr;
use std::sync::Arc;
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{Shortcut, ShortcutEvent, ShortcutState};

pub(super) fn register_plugins(
    builder: tauri::Builder<tauri::Wry>,
) -> tauri::Builder<tauri::Wry> {
    builder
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
                .with_handler(handle_global_shortcut)
                .build(),
        )
}

fn handle_global_shortcut(app: &AppHandle, shortcut: &Shortcut, event: ShortcutEvent) {
    if event.state != ShortcutState::Pressed {
        return;
    }
    let Some(state) = app.try_state::<Arc<AppRuntimeState>>() else {
        return;
    };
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
