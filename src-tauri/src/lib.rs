pub mod certs;
pub mod cli_downloader;
pub mod credman;
pub mod engine;
pub mod mfa_parser;
pub mod models;
pub mod nrpt;
pub mod routes;
pub mod storage;
pub mod tray;
pub mod vpnc_script;

use crate::credman::SecretKind;
use crate::engine::VpnEngine;
use crate::models::{
    ConnectionSnapshot, FetchedCertChain, GlobalConfig, OpenConnectCheckResult, Profile,
    ProfileSecretStatus, ProfileSummary, RoutingMode,
};
use std::path::PathBuf;
use tauri::{AppHandle, Manager, State, WindowEvent};
use uuid::Uuid;

fn err_str(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn build_profile_summary(root: &std::path::Path, profile: Profile) -> ProfileSummary {
    let secrets = ProfileSecretStatus {
        has_vpn_password: credman::has_secret(&profile.id, SecretKind::VpnPassword),
        has_key_password: credman::has_secret(&profile.id, SecretKind::KeyPassword),
    };
    let cert_status = certs::validate_profile_certs(root, &profile);
    let routes_text = storage::read_routes_text(root, &profile.id).unwrap_or_default();
    let (parsed_routes, _) = routes::parse_routes_txt(&routes_text);
    let dns_text = storage::read_dns_domains_text(root, &profile.id).unwrap_or_default();
    let parsed_dns = storage::parse_dns_domains(&dns_text);

    ProfileSummary {
        profile,
        secrets,
        cert_status,
        routes_count: parsed_routes.len(),
        dns_domains_count: parsed_dns.len(),
    }
}

#[tauri::command]
fn get_portable_root() -> Result<String, String> {
    let root = storage::portable_root().map_err(err_str)?;
    Ok(root.to_string_lossy().to_string())
}

#[tauri::command]
fn get_global_config() -> Result<GlobalConfig, String> {
    let root = storage::portable_root().map_err(err_str)?;
    storage::ensure_layout(&root).map_err(err_str)?;
    storage::load_config(&root).map_err(err_str)
}

#[tauri::command]
fn save_global_config(config: GlobalConfig) -> Result<GlobalConfig, String> {
    let root = storage::portable_root().map_err(err_str)?;
    storage::save_config(&root, &config).map_err(err_str)?;
    Ok(config)
}

#[tauri::command]
fn check_openconnect_binary(
    engine: State<'_, VpnEngine>,
    path_override: Option<String>,
) -> Result<OpenConnectCheckResult, String> {
    let root = storage::portable_root().map_err(err_str)?;
    Ok(engine.check_openconnect(&root, path_override.as_deref()))
}

#[tauri::command]
async fn download_openconnect_cli(app: AppHandle) -> Result<OpenConnectCheckResult, String> {
    let root = storage::portable_root().map_err(err_str)?;
    let engine = app.state::<VpnEngine>();
    cli_downloader::download_and_install_cli(&app, &root, &engine)
        .await
        .map_err(err_str)
}

#[tauri::command]
fn list_profiles() -> Result<Vec<ProfileSummary>, String> {
    let root = storage::portable_root().map_err(err_str)?;
    let profiles = storage::list_profiles(&root).map_err(err_str)?;
    Ok(profiles
        .into_iter()
        .map(|p| build_profile_summary(&root, p))
        .collect())
}

#[tauri::command]
fn save_profile(
    app: AppHandle,
    mut profile: Profile,
    vpn_password: Option<String>,
    clear_vpn_password: Option<bool>,
    key_password: Option<String>,
    clear_key_password: Option<bool>,
) -> Result<ProfileSummary, String> {
    let root = storage::portable_root().map_err(err_str)?;
    if profile.id.trim().is_empty() {
        profile.id = format!(
            "p-{}",
            Uuid::new_v4().to_string().chars().take(8).collect::<String>()
        );
    } else {
        profile.id = storage::sanitize_id(&profile.id);
    }

    storage::save_profile(&root, &profile).map_err(err_str)?;

    if clear_vpn_password.unwrap_or(false) {
        let _ = credman::delete_secret(&profile.id, SecretKind::VpnPassword);
    } else if let Some(pw) = vpn_password {
        if !pw.is_empty() {
            credman::set_secret(&profile.id, SecretKind::VpnPassword, &profile.username, &pw)
                .map_err(err_str)?;
        }
    }

    if clear_key_password.unwrap_or(false) {
        let _ = credman::delete_secret(&profile.id, SecretKind::KeyPassword);
    } else if let Some(kpw) = key_password {
        if !kpw.is_empty() {
            credman::set_secret(&profile.id, SecretKind::KeyPassword, &profile.username, &kpw)
                .map_err(err_str)?;
        }
    }

    // If no active profile yet, select this one
    let mut cfg = storage::load_config(&root).unwrap_or_default();
    if cfg.active_profile_id.is_none() {
        cfg.active_profile_id = Some(profile.id.clone());
        let _ = storage::save_config(&root, &cfg);
    }

    tray::refresh_tray(&app);
    Ok(build_profile_summary(&root, profile))
}

#[tauri::command]
fn update_profile_routing_quick(
    profile_id: String,
    routing_mode: RoutingMode,
    split_dns: bool,
) -> Result<ProfileSummary, String> {
    let root = storage::portable_root().map_err(err_str)?;
    let mut profile = storage::load_profile(&root, &profile_id).map_err(err_str)?;
    profile.routing_mode = routing_mode;
    profile.split_dns = split_dns;
    storage::save_profile(&root, &profile).map_err(err_str)?;
    Ok(build_profile_summary(&root, profile))
}

#[tauri::command]
fn delete_profile(app: AppHandle, profile_id: String) -> Result<(), String> {
    let root = storage::portable_root().map_err(err_str)?;
    storage::delete_profile(&root, &profile_id).map_err(err_str)?;
    credman::delete_profile_secrets(&profile_id);

    let mut cfg = storage::load_config(&root).unwrap_or_default();
    if cfg.active_profile_id.as_deref() == Some(profile_id.as_str()) {
        let remaining = storage::list_profiles(&root).unwrap_or_default();
        cfg.active_profile_id = remaining.first().map(|p| p.id.clone());
        let _ = storage::save_config(&root, &cfg);
    }
    tray::refresh_tray(&app);
    Ok(())
}

#[tauri::command]
fn set_active_profile(profile_id: String) -> Result<GlobalConfig, String> {
    let root = storage::portable_root().map_err(err_str)?;
    let mut cfg = storage::load_config(&root).unwrap_or_default();
    cfg.active_profile_id = Some(profile_id);
    storage::save_config(&root, &cfg).map_err(err_str)?;
    Ok(cfg)
}

#[tauri::command]
fn import_cert_into_profile(profile_id: String, source_path: String) -> Result<String, String> {
    let root = storage::portable_root().map_err(err_str)?;
    storage::import_cert_file(&root, &profile_id, &PathBuf::from(source_path)).map_err(err_str)
}

#[tauri::command]
async fn fetch_server_certs(
    profile_id: String,
    server_url: String,
) -> Result<FetchedCertChain, String> {
    let root = storage::portable_root().map_err(err_str)?;
    certs::fetch_server_certificates(&root, &profile_id, &server_url)
        .await
        .map_err(err_str)
}

#[tauri::command]
fn get_profile_routes(profile_id: String) -> Result<String, String> {
    let root = storage::portable_root().map_err(err_str)?;
    storage::read_routes_text(&root, &profile_id).map_err(err_str)
}

#[tauri::command]
fn save_profile_routes(profile_id: String, content: String) -> Result<usize, String> {
    let root = storage::portable_root().map_err(err_str)?;
    storage::write_routes_text(&root, &profile_id, &content).map_err(err_str)?;
    let (parsed, _) = routes::parse_routes_txt(&content);
    Ok(parsed.len())
}

#[tauri::command]
fn get_profile_dns_domains(profile_id: String) -> Result<String, String> {
    let root = storage::portable_root().map_err(err_str)?;
    storage::read_dns_domains_text(&root, &profile_id).map_err(err_str)
}

#[tauri::command]
fn save_profile_dns_domains(profile_id: String, content: String) -> Result<usize, String> {
    let root = storage::portable_root().map_err(err_str)?;
    storage::write_dns_domains_text(&root, &profile_id, &content).map_err(err_str)?;
    Ok(storage::parse_dns_domains(&content).len())
}

#[tauri::command]
fn get_connection_snapshot(engine: State<'_, VpnEngine>) -> ConnectionSnapshot {
    engine.snapshot()
}

#[tauri::command]
fn connect_vpn(
    app: AppHandle,
    engine: State<'_, VpnEngine>,
    profile_id: String,
) -> Result<(), String> {
    let root = storage::portable_root().map_err(err_str)?;
    engine.connect(app, root, profile_id).map_err(err_str)
}

#[tauri::command]
async fn disconnect_vpn(app: AppHandle) -> Result<(), String> {
    let root = storage::portable_root().map_err(err_str)?;
    let app_clone = app.clone();
    tokio::task::spawn_blocking(move || {
        let engine = app_clone.state::<VpnEngine>();
        engine.disconnect(&app_clone, &root)
    })
    .await
    .map_err(err_str)?
    .map_err(err_str)
}

#[tauri::command]
fn submit_mfa(
    app: AppHandle,
    engine: State<'_, VpnEngine>,
    prompt_id: String,
    response: String,
    remember_choice: Option<bool>,
) -> Result<(), String> {
    let root = storage::portable_root().map_err(err_str)?;
    engine
        .submit_mfa_response(&app, &root, &prompt_id, &response, remember_choice.unwrap_or(false))
        .map_err(err_str)
}

#[tauri::command]
fn send_console_input(engine: State<'_, VpnEngine>, text: String) -> Result<(), String> {
    engine.send_raw_input(&text).map_err(err_str)
}

#[tauri::command]
fn force_cleanup_network(app: AppHandle) -> Result<Vec<String>, String> {
    let root = storage::portable_root().map_err(err_str)?;
    let logs = vpnc_script::rollback_active_session(&root);
    for l in &logs {
        VpnEngine::emit_log(&app, "info", l);
    }
    Ok(logs)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(VpnEngine::new())
        .setup(|app| {
            let root = storage::portable_root().unwrap_or_else(|_| PathBuf::from("."));
            let _ = storage::ensure_layout(&root);
            VpnEngine::init_log_file(&root);

            // Self-healing rollback if a previous VPN session terminated abnormally
            let recovered = vpnc_script::rollback_active_session(&root);
            if !recovered.is_empty() {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(800));
                    for msg in recovered {
                        VpnEngine::emit_log(
                            &handle,
                            "warn",
                            format!("Автовосстановление после прошлого запуска: {}", msg),
                        );
                    }
                });
            }

            tray::setup_tray(app.handle())?;
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                let root = storage::portable_root().unwrap_or_else(|_| PathBuf::from("."));
                let cfg = storage::load_config(&root).unwrap_or_default();
                if cfg.minimize_to_tray_on_close {
                    api.prevent_close();
                    let _ = window.hide();
                } else {
                    let app = window.app_handle();
                    let engine = app.state::<VpnEngine>();
                    let _ = engine.disconnect(app, &root);
                }
            }
            WindowEvent::Resized(_) => {
                if window.is_minimized().unwrap_or(false) && window.is_visible().unwrap_or(true) {
                    let root = storage::portable_root().unwrap_or_else(|_| PathBuf::from("."));
                    let cfg = storage::load_config(&root).unwrap_or_default();
                    if cfg.minimize_to_tray_on_close {
                        let _ = window.hide();
                    }
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            get_portable_root,
            get_global_config,
            save_global_config,
            check_openconnect_binary,
            download_openconnect_cli,
            list_profiles,
            save_profile,
            update_profile_routing_quick,
            delete_profile,
            set_active_profile,
            import_cert_into_profile,
            fetch_server_certs,
            get_profile_routes,
            save_profile_routes,
            get_profile_dns_domains,
            save_profile_dns_domains,
            get_connection_snapshot,
            connect_vpn,
            disconnect_vpn,
            submit_mfa,
            send_console_input,
            force_cleanup_network,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
