#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if axon_desktop_lib::native_host::should_run_as_native_host(&args) {
        let code = axon_desktop_lib::native_host::run_stdio();
        std::process::exit(code);
    }
    #[cfg(feature = "multi-instance")]
    if let Some(code) = axon_desktop_lib::multi_instance::try_handle_cli_launch(&args) {
        std::process::exit(code);
    }
    #[cfg(not(feature = "multi-instance"))]
    if args
        .iter()
        .skip(1)
        .any(|a| a == "--launch-instance" || a.starts_with("--launch-instance="))
    {
        eprintln!(
            "[Axon --launch-instance] 当前 Lite 版本未包含多开管理器，请安装 Full 版本后再通过实例快捷方式启动"
        );
        std::process::exit(2);
    }
    axon_desktop_lib::platform::ensure_webview2_ready_or_exit();
    axon_desktop_lib::run();
}
