#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Fast-path: when invoked by OpenConnect as `--script`, execute the built-in
    // vpnc-script helper without initializing Tauri / WebView2.
    if std::env::args().any(|a| a == "--vpnc-script-helper") {
        if let Err(e) = openconnect_tray_lib::vpnc_script::run_helper_from_env() {
            eprintln!("[vpnc-script] ERROR: {:#}", e);
            std::process::exit(1);
        }
        return;
    }

    openconnect_tray_lib::run();
}
