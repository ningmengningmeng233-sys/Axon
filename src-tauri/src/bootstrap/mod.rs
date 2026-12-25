mod loops;
mod menu;
mod plugins;
mod setup;
mod shutdown;
mod sinks;
mod window_events;

use crate::config::AppDataPaths;
use crate::tray::handle_menu_action;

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
                &format!(
                    "无法定位程序或数据目录：{}\n请将其解压到非系统保护的普通文件夹（例如桌面）后重试。",
                    e
                ),
            );
            return;
        }
    };

    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);

    let builder = plugins::register_plugins(tauri::Builder::default())
        .invoke_handler(crate::ipc::invoke_handler())
        .on_menu_event(|app, event| {
            handle_menu_action(app, event.id.as_ref());
        })
        .on_window_event(window_events::handle_window_event)
        .setup(move |app| setup::run_setup(app, paths, stop_rx));

    match builder.build(tauri::generate_context!()) {
        Ok(app) => {
            app.run(move |app_handle, event| {
                shutdown::handle_run_event(app_handle, event, &stop_tx);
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
