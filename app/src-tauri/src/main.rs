// Prevents an extra console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Started by a browser as its native-messaging host: answer and exit, no window.
    if app_lib::is_host_invocation(&args) {
        app_lib::run_host();
        return;
    }
    // Run by the installer and uninstaller.
    if args.iter().any(|a| a == "--register") {
        let _ = app_lib::register_browsers();
        return;
    }
    if args.iter().any(|a| a == "--unregister") {
        app_lib::unregister_browsers();
        return;
    }
    app_lib::run();
}
