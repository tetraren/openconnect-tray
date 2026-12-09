use crate::engine::VpnEngine;
use crate::models::ConnectionStatus;
use crate::storage;
use tauri::image::Image;
use tauri::menu::{IconMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

pub const TRAY_ID: &str = "main-tray";
const PROFILE_ITEM_PREFIX: &str = "tray_profile:";

fn render_status_shield_rgba(status: ConnectionStatus) -> Vec<u8> {
    let size = 32usize;
    let mut buf = vec![0u8; size * size * 4];

    let (fill_r, fill_g, fill_b, border_r, border_g, border_b) = match status {
        ConnectionStatus::Disconnected => (46, 46, 52, 195, 195, 205),
        ConnectionStatus::Connecting
        | ConnectionStatus::WaitingMfa
        | ConnectionStatus::Disconnecting => (180, 125, 18, 250, 204, 21),
        ConnectionStatus::Connected => (22, 163, 74, 134, 239, 172),
        ConnectionStatus::Error => (185, 28, 28, 252, 165, 165),
    };

    let inside_shield = |nx: f32, ny: f32| -> bool {
        if ny < -0.82 || ny > 0.88 {
            return false;
        }
        let top_y = -0.82 + 0.14 * nx * nx;
        if ny < top_y {
            return false;
        }
        let half_w = if ny <= 0.05 {
            0.72
        } else {
            let t = (ny - 0.05) / (0.88 - 0.05);
            0.72 * (1.0 - t.powf(1.55))
        };
        nx.abs() <= half_w
    };

    for y in 0..size {
        for x in 0..size {
            let nx = ((x as f32 + 0.5) / size as f32) * 2.0 - 1.0;
            let ny = ((y as f32 + 0.5) / size as f32) * 2.0 - 1.0;
            let outer = inside_shield(nx, ny);
            let inner = inside_shield(nx * 1.22, ny * 1.20 - 0.01);
            let idx = (y * size + x) * 4;
            if outer {
                if inner {
                    buf[idx] = fill_r;
                    buf[idx + 1] = fill_g;
                    buf[idx + 2] = fill_b;
                    buf[idx + 3] = 255;
                } else {
                    buf[idx] = border_r;
                    buf[idx + 1] = border_g;
                    buf[idx + 2] = border_b;
                    buf[idx + 3] = 255;
                }
            }
        }
    }
    buf
}

/// Renders a crisp anti-aliased 16x16 circular status dot (green/red/amber) for tray menu items.
fn render_dot_rgba(r: u8, g: u8, b: u8) -> Vec<u8> {
    let size = 16usize;
    let mut buf = vec![0u8; size * size * 4];
    let center = (size as f32) / 2.0;
    let radius = 4.6f32;

    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 + 0.5) - center;
            let dy = (y as f32 + 0.5) - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let alpha = if dist <= radius - 0.8 {
                255u8
            } else if dist < radius + 0.8 {
                (((radius + 0.8 - dist) / 1.6).clamp(0.0, 1.0) * 255.0) as u8
            } else {
                0u8
            };
            if alpha > 0 {
                let idx = (y * size + x) * 4;
                buf[idx] = r;
                buf[idx + 1] = g;
                buf[idx + 2] = b;
                buf[idx + 3] = alpha;
            }
        }
    }
    buf
}

fn is_active_vpn_status(status: ConnectionStatus) -> bool {
    matches!(
        status,
        ConnectionStatus::Connected
            | ConnectionStatus::Connecting
            | ConnectionStatus::WaitingMfa
            | ConnectionStatus::Disconnecting
    )
}

fn status_tooltip(status: ConnectionStatus) -> &'static str {
    match status {
        ConnectionStatus::Disconnected => "OpenConnect Tray — Отключено",
        ConnectionStatus::Connecting => "OpenConnect Tray — Подключение...",
        ConnectionStatus::WaitingMfa => "OpenConnect Tray — Требуется MFA",
        ConnectionStatus::Connected => "OpenConnect Tray — Подключено",
        ConnectionStatus::Disconnecting => "OpenConnect Tray — Отключение...",
        ConnectionStatus::Error => "OpenConnect Tray — Ошибка подключения",
    }
}

pub fn build_tray_menu(
    app: &AppHandle,
    status: ConnectionStatus,
    connected_profile_id: Option<&str>,
) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::new(app)?;

    let status_item =
        MenuItem::with_id(app, "tray_status", status_tooltip(status), false, None::<&str>)?;
    menu.append(&status_item)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;

    // List all profiles with colored status dots (green = connected, amber = connecting, red = disconnected)
    let profiles = storage::portable_root()
        .ok()
        .and_then(|root| storage::list_profiles(&root).ok())
        .unwrap_or_default();

    if !profiles.is_empty() {
        for profile in &profiles {
            let is_this_profile = connected_profile_id == Some(profile.id.as_str());
            let (r, g, b) = if is_this_profile && status == ConnectionStatus::Connected {
                (34, 197, 94) // green
            } else if is_this_profile && is_active_vpn_status(status) {
                (245, 158, 11) // amber
            } else {
                (239, 68, 68) // red
            };

            let dot = Image::new_owned(render_dot_rgba(r, g, b), 16, 16);
            let item_id = format!("{}{}", PROFILE_ITEM_PREFIX, profile.id);
            let item = IconMenuItem::with_id(app, item_id, &profile.name, true, Some(dot), None::<&str>)?;
            menu.append(&item)?;
        }
        menu.append(&PredefinedMenuItem::separator(app)?)?;
    }

    if is_active_vpn_status(status) {
        let disconnect_item =
            MenuItem::with_id(app, "tray_disconnect", "Отключиться", true, None::<&str>)?;
        menu.append(&disconnect_item)?;
    }

    let open_item = MenuItem::with_id(app, "tray_open", "Открыть окно", true, None::<&str>)?;
    menu.append(&open_item)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;

    let quit_label = if is_active_vpn_status(status) {
        "Выход и отключение"
    } else {
        "Выход"
    };
    let quit_item = MenuItem::with_id(app, "tray_quit", quit_label, true, None::<&str>)?;
    menu.append(&quit_item)?;

    Ok(menu)
}

pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let icon = Image::new_owned(
        render_status_shield_rgba(ConnectionStatus::Disconnected),
        32,
        32,
    );
    let menu = build_tray_menu(app, ConnectionStatus::Disconnected, None)?;

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip(status_tooltip(ConnectionStatus::Disconnected))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(win) = app.get_webview_window("main") {
                    if win.is_visible().unwrap_or(false) {
                        let _ = win.hide();
                    } else {
                        let _ = win.show();
                        let _ = win.unminimize();
                        let _ = win.set_focus();
                    }
                }
            }
        })
        .on_menu_event(|app, event| {
            let id = event.id.as_ref();
            if let Some(profile_id) = id.strip_prefix(PROFILE_ITEM_PREFIX) {
                let target_id = profile_id.to_string();
                let app_clone = app.clone();
                std::thread::spawn(move || {
                    let engine = app_clone.state::<VpnEngine>();
                    let snap = engine.snapshot();
                    let Ok(root) = storage::portable_root() else {
                        return;
                    };

                    // Clicking the currently active/connected profile disconnects it
                    if snap.profile_id.as_deref() == Some(target_id.as_str())
                        && is_active_vpn_status(snap.status)
                    {
                        let _ = engine.disconnect(&app_clone, &root);
                        return;
                    }

                    // If another profile is active, disconnect it cleanly first
                    if is_active_vpn_status(snap.status) {
                        let _ = engine.disconnect(&app_clone, &root);
                    }

                    // Set as active profile and notify frontend dropdown
                    if let Ok(mut cfg) = storage::load_config(&root) {
                        cfg.active_profile_id = Some(target_id.clone());
                        let _ = storage::save_config(&root, &cfg);
                        let _ = app_clone.emit("profiles-updated", &target_id);
                    }

                    if let Err(e) = engine.connect(app_clone.clone(), root, target_id) {
                        VpnEngine::emit_log(
                            &app_clone,
                            "error",
                            format!("Ошибка подключения: {}", e),
                        );
                    }
                });
                return;
            }

            match id {
                "tray_open" => {
                    if let Some(win) = app.get_webview_window("main") {
                        let _ = win.show();
                        let _ = win.unminimize();
                        let _ = win.set_focus();
                    }
                }
                "tray_disconnect" => {
                    let app_clone = app.clone();
                    std::thread::spawn(move || {
                        let engine = app_clone.state::<VpnEngine>();
                        if let Ok(root) = storage::portable_root() {
                            let _ = engine.disconnect(&app_clone, &root);
                        }
                    });
                }
                "tray_quit" => {
                    let engine = app.state::<VpnEngine>();
                    if let Ok(root) = storage::portable_root() {
                        let _ = engine.disconnect(app, &root);
                    }
                    app.exit(0);
                }
                _ => {}
            }
        })
        .build(app)?;

    Ok(())
}

pub fn update_tray_status(
    app: &AppHandle,
    status: ConnectionStatus,
    connected_profile_id: Option<&str>,
) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let icon = Image::new_owned(render_status_shield_rgba(status), 32, 32);
        let _ = tray.set_icon(Some(icon));
        let _ = tray.set_tooltip(Some(status_tooltip(status)));
        if let Ok(menu) = build_tray_menu(app, status, connected_profile_id) {
            let _ = tray.set_menu(Some(menu));
        }
    }
}

pub fn refresh_tray(app: &AppHandle) {
    let engine = app.state::<VpnEngine>();
    let snap = engine.snapshot();
    update_tray_status(app, snap.status, snap.profile_id.as_deref());
}
