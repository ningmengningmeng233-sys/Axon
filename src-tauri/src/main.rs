#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    lingoball_v2_lib::platform::ensure_webview2_ready_or_exit();
    lingoball_v2_lib::run();
}
