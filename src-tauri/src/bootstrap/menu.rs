use crate::i18n::{
    current_locale, tray_labels, tray_tooltip_for_tunnel, tray_tooltip_with_update, window_title,
    UiLocale, WINDOW_LABELS,
};
use crate::tunnel::TunnelState;
use crate::windows::{embedded_app_icon, toggle_main_panel};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager,
};

fn build_tray_menu(handle: &AppHandle, locale: UiLocale) -> tauri::Result<Menu<tauri::Wry>> {
    let labels = tray_labels(locale);
    let item_toggle = MenuItem::with_id(handle, "toggle", labels.toggle, true, None::<&str>)?;
    let item_dash = MenuItem::with_id(handle, "dashboard", labels.dashboard, true, None::<&str>)?;
    let item_ball =
        MenuItem::with_id(handle, "toggle_ball", labels.toggle_ball, true, None::<&str>)?;
    let item_reset_ball = MenuItem::with_id(
        handle,
        "reset_ball_pos",
        labels.reset_ball_pos,
        true,
        None::<&str>,
    )?;
    let item_start =
        MenuItem::with_id(handle, "start_stop", labels.start_stop, true, None::<&str>)?;
    let item_kill = MenuItem::with_id(handle, "kill", labels.kill, true, None::<&str>)?;
    let item_quit = MenuItem::with_id(handle, "quit", labels.quit, true, None::<&str>)?;

    Menu::with_items(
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
    )
}

/// Builds the system tray icon and menu.
/// Menu actions are dispatched globally via `Builder::on_menu_event`.
pub(super) fn build_system_tray(app: &tauri::App) {
    let _ = try_build_system_tray(app);
}

fn try_build_system_tray(app: &tauri::App) -> tauri::Result<()> {
    let handle = app.handle();
    let locale = current_locale();
    let menu = build_tray_menu(handle, locale)?;

    let mut tray = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip(tray_tooltip_for_tunnel(locale, &TunnelState::Off));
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

/// Live-updates the system tray menu labels and tooltip for `locale` without restarting.
pub(crate) fn refresh_system_tray_locale(
    app: &AppHandle,
    locale: UiLocale,
    tunnel_state: &TunnelState,
) {
    if let Some(tray) = app.tray_by_id("main-tray") {
        if let Ok(menu) = build_tray_menu(app, locale) {
            let _ = tray.set_menu(Some(menu));
        }
        let _ = tray.set_tooltip(Some(tray_tooltip_for_tunnel(locale, tunnel_state)));
    }
}

/// Live-updates the system tray tooltip with an optional new-version badge.
pub(crate) fn refresh_tray_update_hint(
    app: &AppHandle,
    tunnel_state: &TunnelState,
    latest_version: Option<&str>,
) {
    if let Some(tray) = app.tray_by_id("main-tray") {
        let locale = current_locale();
        let _ = tray.set_tooltip(Some(tray_tooltip_with_update(
            locale,
            tunnel_state,
            latest_version,
        )));
    }
}

/// Live-updates the window title of every currently open desktop window for `locale`.
pub(crate) fn refresh_window_titles_locale(app: &AppHandle, locale: UiLocale) {
    for label in WINDOW_LABELS {
        if let (Some(win), Some(title)) = (app.get_webview_window(label), window_title(locale, label)) {
            let _ = win.set_title(title);
        }
    }
}
