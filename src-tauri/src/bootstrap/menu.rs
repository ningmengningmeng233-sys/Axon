use crate::windows::{embedded_app_icon, toggle_main_panel};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

/// Builds the system tray icon and menu.
/// Menu actions are dispatched globally via `Builder::on_menu_event`.
pub(super) fn build_system_tray(app: &tauri::App) {
    let _ = try_build_system_tray(app);
}

fn try_build_system_tray(app: &tauri::App) -> tauri::Result<()> {
    let handle = app.handle();
    let item_toggle = MenuItem::with_id(handle, "toggle", "显示/隐藏面板", true, None::<&str>)?;
    let item_dash = MenuItem::with_id(handle, "dashboard", "打开用量统计", true, None::<&str>)?;
    let item_ball =
        MenuItem::with_id(handle, "toggle_ball", "显示 / 隐藏悬浮球", true, None::<&str>)?;
    let item_reset_ball =
        MenuItem::with_id(handle, "reset_ball_pos", "找回悬浮球位置", true, None::<&str>)?;
    let item_start =
        MenuItem::with_id(handle, "start_stop", "开始 / 停止连接", true, None::<&str>)?;
    let item_kill = MenuItem::with_id(handle, "kill", "立刻断开", true, None::<&str>)?;
    let item_quit = MenuItem::with_id(handle, "quit", "退出智枢", true, None::<&str>)?;

    let menu = Menu::with_items(
        handle,
        &[
            &item_toggle,
            &item_dash,
            &item_ball,
            &item_reset_ball,
            &item_start,
            &item_kill,
            &item_quit,
        ],
    )?;

    let mut tray = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip("智枢 试验版 · LingoHub — 未连接");
    if let Some(icon) = embedded_app_icon().or_else(|| app.default_window_icon().cloned()) {
        tray = tray.icon(icon);
    }
    tray.on_tray_icon_event(|tray, event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            toggle_main_panel(tray.app_handle());
        }
    })
    .build(app)?;

    Ok(())
}
