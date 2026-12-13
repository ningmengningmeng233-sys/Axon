#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if lingoball_v2_lib::native_host::should_run_as_native_host(&args) {
        let code = lingoball_v2_lib::native_host::run_stdio();
        std::process::exit(code);
    }
    lingoball_v2_lib::platform::ensure_webview2_ready_or_exit();
    lingoball_v2_lib::run();
}
