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
pub mod updater;
pub mod vpnc_script;
pub mod window_manager;

use crate::credman::SecretKind;
use crate::engine::VpnEngine;
use crate::models::{
    ConnectionSnapshot, FetchedCertChain, GlobalConfig, OpenConnectCheckResult, Profile,
    ProfileSecretStatus, ProfileSummary, RoutingMode, UiSnapshot, UpdateCheckResult,
};
use crate::updater::UpdateState;
use crate::window_manager::{WindowManager, MAIN_WINDOW_LABEL};
use std::path::PathBuf;
use tauri::{AppHandle, Manager, RunEvent, State, WindowEvent};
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
fn save_global_config(mut config: GlobalConfig) -> Result<GlobalConfig, String> {
    let root = storage::portable_root().map_err(err_str)?;
    // Preserve persisted skipped-update markers managed by updater commands
    if let Ok(existing) = storage::load_config(&root) {
        if config.skipped_app_version.is_none() {
            config.skipped_app_version = existing.skipped_app_version;
        }
        if config.skipped_cli_version.is_none() {
            config.skipped_cli_version = existing.skipped_cli_version;
        }
    }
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
    let res = cli_downloader::download_and_install_cli(&app, &root, &engine)
        .await
        .map_err(err_str)?;
    app.state::<UpdateState>()
        .mark_cli_updated(&app, &root, res.version_line.clone());
    Ok(res)
}

#[tauri::command]
async fn update_openconnect_cli(app: AppHandle) -> Result<OpenConnectCheckResult, String> {
    let root = storage::portable_root().map_err(err_str)?;
    let engine = app.state::<VpnEngine>();
    let updates = app.state::<UpdateState>();
    let preferred = updates.get_latest_cli_artifact();
    let res = cli_downloader::update_installed_cli(&app, &root, &engine, preferred)
        .await
        .map_err(err_str)?;
    updates.mark_cli_updated(&app, &root, res.version_line.clone());
    Ok(res)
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
fn get_ui_snapshot(engine: State<'_, VpnEngine>) -> UiSnapshot {
    engine.ui_snapshot()
}

#[tauri::command]
fn clear_logs(app: AppHandle, engine: State<'_, VpnEngine>) -> u64 {
    engine.clear_logs(&app)
}

#[tauri::command]
fn ui_ready(app: AppHandle, wm: State<'_, WindowManager>) {
    wm.on_ui_ready(&app);
}

#[tauri::command]
fn set_unload_inhibited(app: AppHandle, wm: State<'_, WindowManager>, inhibited: bool) {
    wm.set_unload_inhibited(&app, inhibited);
}

#[tauri::command]
fn get_app_version() -> String {
    UpdateState::current_version()
}

#[tauri::command]
fn get_cached_update(updates: State<'_, UpdateState>) -> Result<Option<UpdateCheckResult>, String> {
    let root = storage::portable_root().map_err(err_str)?;
    Ok(updates.get_cached(&root))
}

#[tauri::command]
fn skip_update(
    app: AppHandle,
    updates: State<'_, UpdateState>,
    target: String,
    version_id: String,
) -> Result<Option<UpdateCheckResult>, String> {
    let root = storage::portable_root().map_err(err_str)?;
    updates
        .skip_update(&app, &root, &target, &version_id)
        .map_err(err_str)
}

#[tauri::command]
async fn check_for_updates(app: AppHandle) -> Result<UpdateCheckResult, String> {
    let root = storage::portable_root().map_err(err_str)?;
    let engine = app.state::<VpnEngine>();
    let state = app.state::<UpdateState>();
    Ok(updater::check_all_updates(Some(&app), &root, &engine, &state, true).await)
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    updater::open_release_url(&url).map_err(err_str)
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
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(VpnEngine::new())
        .manage(WindowManager::new())
        .manage(UpdateState::new())
        .setup(|app| {
            let root = storage::portable_root().unwrap_or_else(|_| PathBuf::from("."));
            let _ = storage::ensure_layout(&root);
            VpnEngine::init_log_file(&root);

            if let Some(main_win) = app.get_webview_window(MAIN_WINDOW_LABEL) {
                app.state::<WindowManager>().record_geometry(&main_win);
            }

            // One-shot startup update check for both openconnect-tray and openconnect-cli
            let startup_cfg = storage::load_config(&root).unwrap_or_default();
            if startup_cfg.check_updates {
                let handle = app.handle().clone();
                let root_clone = root.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    let engine = handle.state::<VpnEngine>();
                    let state = handle.state::<UpdateState>();
                    let _ = updater::check_all_updates(
                        Some(&handle),
                        &root_clone,
                        &engine,
                        &state,
                        false,
                    )
                    .await;
                });
            }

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
        .on_window_event(|window, event| {
            if window.label() != MAIN_WINDOW_LABEL {
                return;
            }
            let app = window.app_handle();
            match event {
                WindowEvent::CloseRequested { api, .. } => {
                    let root = storage::portable_root().unwrap_or_else(|_| PathBuf::from("."));
                    let cfg = storage::load_config(&root).unwrap_or_default();
                    if cfg.minimize_to_tray_on_close {
                        api.prevent_close();
                        app.state::<WindowManager>().hide_to_tray(app);
                    } else {
                        app.state::<WindowManager>().begin_shutdown();
                        let engine = app.state::<VpnEngine>();
                        let _ = engine.disconnect(app, &root);
                    }
                }
                WindowEvent::Resized(_) => {
                    if window.is_minimized().unwrap_or(false) {
                        let root = storage::portable_root().unwrap_or_else(|_| PathBuf::from("."));
                        let cfg = storage::load_config(&root).unwrap_or_default();
                        if cfg.minimize_to_tray_on_close {
                            app.state::<WindowManager>().hide_to_tray(app);
                        }
                    } else if let Some(wv) = app.get_webview_window(MAIN_WINDOW_LABEL) {
                        app.state::<WindowManager>().record_geometry(&wv);
                    }
                }
                WindowEvent::Moved(_) => {
                    if let Some(wv) = app.get_webview_window(MAIN_WINDOW_LABEL) {
                        app.state::<WindowManager>().record_geometry(&wv);
                    }
                }
                WindowEvent::Destroyed => {
                    app.state::<WindowManager>().on_window_destroyed(app);
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_portable_root,
            get_global_config,
            save_global_config,
            check_openconnect_binary,
            download_openconnect_cli,
            update_openconnect_cli,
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
            get_ui_snapshot,
            clear_logs,
            ui_ready,
            set_unload_inhibited,
            get_app_version,
            get_cached_update,
            skip_update,
            check_for_updates,
            open_external_url,
            connect_vpn,
            disconnect_vpn,
            submit_mfa,
            send_console_input,
            force_cleanup_network,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app_handle, event| {
        if let RunEvent::ExitRequested { api, code, .. } = event {
            if code.is_none() {
                let wm = app_handle.state::<WindowManager>();
                if !wm.is_shutting_down() {
                    let root = storage::portable_root().unwrap_or_else(|_| PathBuf::from("."));
                    let cfg = storage::load_config(&root).unwrap_or_default();
                    if cfg.minimize_to_tray_on_close {
                        api.prevent_exit();
                    }
                }
            }
        }
    });
}
