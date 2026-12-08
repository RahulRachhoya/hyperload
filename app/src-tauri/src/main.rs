// Prevents an extra console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Started by a browser as its native-messaging host: answer and exit, no window.
    if app_lib::is_host_invocation(&args) {
        app_lib::run_host();
        return;
    }
    app_lib::run();
}
