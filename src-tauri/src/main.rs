#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if axon_desktop_lib::native_host::should_run_as_native_host(&args) {
        let code = axon_desktop_lib::native_host::run_stdio();
        std::process::exit(code);
    }
    axon_desktop_lib::platform::ensure_webview2_ready_or_exit();
    axon_desktop_lib::run();
}
