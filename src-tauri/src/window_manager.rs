use crate::engine::VpnEngine;
use crate::storage;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{
    AppHandle, Manager, PhysicalPosition, PhysicalSize, Position, Size, WebviewWindow,
    WebviewWindowBuilder,
};

pub const MAIN_WINDOW_LABEL: &str = "main";
pub const UNLOAD_GRACE: Duration = Duration::from_secs(60);
const UI_READY_FALLBACK_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowPhase {
    Absent,
    Creating,
    AwaitingReady,
    Visible,
    Hidden,
    Destroying,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowIntent {
    None,
    User,
    Auth(u64),
    Error(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SavedGeometry {
    position: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    maximized: bool,
}

struct WindowManagerState {
    phase: WindowPhase,
    window_gen: u64,
    hide_gen: u64,
    show_intent: ShowIntent,
    auto_shown_attempt: Option<u64>,
    ready_received: bool,
    ui_inhibited: bool,
    shutting_down: bool,
    saved_geometry: Option<SavedGeometry>,
}

pub struct WindowManager {
    state: Mutex<WindowManagerState>,
}

impl WindowManager {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(WindowManagerState {
                phase: WindowPhase::Visible,
                window_gen: 1,
                hide_gen: 0,
                show_intent: ShowIntent::None,
                auto_shown_attempt: None,
                ready_received: false,
                ui_inhibited: false,
                shutting_down: false,
                saved_geometry: None,
            }),
        }
    }

    pub fn is_shutting_down(&self) -> bool {
        self.state.lock().unwrap().shutting_down
    }

    pub fn begin_shutdown(&self) {
        let mut st = self.state.lock().unwrap();
        st.shutting_down = true;
        st.show_intent = ShowIntent::None;
        st.auto_shown_attempt = None;
        st.hide_gen += 1;
    }

    /// Captures current normal (non-minimized) window bounds into memory for later recreation.
    pub fn record_geometry(&self, win: &WebviewWindow) {
        if win.is_minimized().unwrap_or(false) || !win.is_visible().unwrap_or(false) {
            return;
        }
        let maximized = win.is_maximized().unwrap_or(false);
        let mut st = self.state.lock().unwrap();
        if maximized {
            if let Some(geom) = st.saved_geometry.as_mut() {
                geom.maximized = true;
            }
            return;
        }

        if let (Ok(pos), Ok(size)) = (win.outer_position(), win.inner_size()) {
            if is_valid_normal_geometry(pos, size) {
                st.saved_geometry = Some(SavedGeometry {
                    position: pos,
                    size,
                    maximized: false,
                });
            }
        }
    }

    /// Left-click on tray icon: hides if currently visible, otherwise opens/focuses.
    pub fn toggle_user(&self, app: &AppHandle) {
        let is_visible = {
            let st = self.state.lock().unwrap();
            st.phase == WindowPhase::Visible
        };
        if is_visible {
            self.hide_to_tray(app);
        } else {
            self.show_user(app);
        }
    }

    /// User explicitly requested to open/focus the main window (tray click / menu "Открыть окно").
    /// Cancels any pending auto-hide from an auth attempt.
    pub fn show_user(&self, app: &AppHandle) {
        enum Action {
            FocusExisting,
            Create(u64, Option<SavedGeometry>),
            Wait,
        }

        let action = {
            let mut st = self.state.lock().unwrap();
            if st.shutting_down {
                return;
            }
            st.show_intent = ShowIntent::User;
            st.auto_shown_attempt = None;
            st.hide_gen += 1;

            match st.phase {
                WindowPhase::Visible => Action::FocusExisting,
                WindowPhase::Hidden => {
                    st.phase = WindowPhase::Visible;
                    st.show_intent = ShowIntent::None;
                    Action::FocusExisting
                }
                WindowPhase::Absent => {
                    st.phase = WindowPhase::Creating;
                    st.window_gen += 1;
                    st.ready_received = false;
                    Action::Create(st.window_gen, st.saved_geometry)
                }
                WindowPhase::Creating | WindowPhase::AwaitingReady | WindowPhase::Destroying => {
                    Action::Wait
                }
            }
        };

        match action {
            Action::FocusExisting => {
                if let Some(win) = app.get_webview_window(MAIN_WINDOW_LABEL) {
                    present_window(&win, false);
                } else {
                    // Window disappeared unexpectedly — recover by creating it
                    self.recover_absent_and_show(app, ShowIntent::User, None);
                }
            }
            Action::Create(gen, geom) => {
                spawn_create_window(app.clone(), gen, geom);
            }
            Action::Wait => {}
        }
    }

    /// Engine requests bringing the window to front for interactive MFA or Push confirmation.
    pub fn show_for_auth(&self, app: &AppHandle, attempt_id: u64) {
        enum Action {
            FocusExisting,
            Create(u64, Option<SavedGeometry>),
            Wait,
        }

        let action = {
            let mut st = self.state.lock().unwrap();
            if st.shutting_down {
                return;
            }
            match st.phase {
                WindowPhase::Visible => {
                    // Already visible: keep existing auto_shown_attempt (None if user opened it)
                    Action::FocusExisting
                }
                WindowPhase::Hidden => {
                    st.phase = WindowPhase::Visible;
                    st.hide_gen += 1;
                    st.show_intent = ShowIntent::None;
                    st.auto_shown_attempt = Some(attempt_id);
                    Action::FocusExisting
                }
                WindowPhase::Absent => {
                    st.phase = WindowPhase::Creating;
                    st.window_gen += 1;
                    st.ready_received = false;
                    st.show_intent = ShowIntent::Auth(attempt_id);
                    st.auto_shown_attempt = Some(attempt_id);
                    Action::Create(st.window_gen, st.saved_geometry)
                }
                WindowPhase::Creating | WindowPhase::AwaitingReady | WindowPhase::Destroying => {
                    if st.show_intent != ShowIntent::User {
                        st.show_intent = ShowIntent::Auth(attempt_id);
                        st.auto_shown_attempt = Some(attempt_id);
                    }
                    Action::Wait
                }
            }
        };

        match action {
            Action::FocusExisting => {
                if let Some(win) = app.get_webview_window(MAIN_WINDOW_LABEL) {
                    present_window(&win, true);
                } else {
                    self.recover_absent_and_show(app, ShowIntent::Auth(attempt_id), Some(attempt_id));
                }
            }
            Action::Create(gen, geom) => {
                spawn_create_window(app.clone(), gen, geom);
            }
            Action::Wait => {}
        }
    }

    /// Called when VPN reaches Connected for `attempt_id`.
    /// Auto-hides the window back to tray ONLY if it was auto-shown for this attempt.
    pub fn on_auth_connected(&self, app: &AppHandle, attempt_id: u64) {
        enum Action {
            HideNow,
            Rearm(u64, u64),
            None,
        }

        let action = {
            let mut st = self.state.lock().unwrap();
            if st.show_intent == ShowIntent::Auth(attempt_id) {
                st.show_intent = ShowIntent::None;
            }
            if st.auto_shown_attempt == Some(attempt_id) {
                st.auto_shown_attempt = None;
                match st.phase {
                    WindowPhase::Visible => Action::HideNow,
                    WindowPhase::Hidden => {
                        st.hide_gen += 1;
                        Action::Rearm(st.window_gen, st.hide_gen)
                    }
                    _ => Action::None,
                }
            } else if st.phase == WindowPhase::Hidden {
                st.hide_gen += 1;
                Action::Rearm(st.window_gen, st.hide_gen)
            } else {
                Action::None
            }
        };

        match action {
            Action::HideNow => self.hide_to_tray(app),
            Action::Rearm(win_gen, hide_gen) => schedule_unload_timer(app.clone(), win_gen, hide_gen),
            Action::None => {}
        }
    }

    /// Called when VPN fails with an error for `attempt_id`.
    /// Keeps the window open (never auto-hides) so the user can inspect logs.
    pub fn on_auth_error(&self, app: &AppHandle, attempt_id: u64) {
        let rearm = {
            let mut st = self.state.lock().unwrap();
            if st.auto_shown_attempt == Some(attempt_id) {
                st.auto_shown_attempt = None;
            }
            if st.show_intent == ShowIntent::Auth(attempt_id) {
                st.show_intent = ShowIntent::Error(attempt_id);
            }
            if st.phase == WindowPhase::Hidden {
                st.hide_gen += 1;
                Some((st.window_gen, st.hide_gen))
            } else {
                None
            }
        };

        if let Some((win_gen, hide_gen)) = rearm {
            schedule_unload_timer(app.clone(), win_gen, hide_gen);
        }
    }

    /// Called when an auth attempt is cleanly cancelled / disconnected.
    pub fn on_auth_ended(&self, app: &AppHandle, attempt_id: u64) {
        let rearm = {
            let mut st = self.state.lock().unwrap();
            if st.show_intent == ShowIntent::Auth(attempt_id) {
                st.show_intent = ShowIntent::None;
            }
            if st.auto_shown_attempt == Some(attempt_id) {
                st.auto_shown_attempt = None;
            }
            if st.phase == WindowPhase::Hidden {
                st.hide_gen += 1;
                Some((st.window_gen, st.hide_gen))
            } else {
                None
            }
        };

        if let Some((win_gen, hide_gen)) = rearm {
            schedule_unload_timer(app.clone(), win_gen, hide_gen);
        }
    }

    /// Hides the window to system tray immediately and schedules delayed WebView2 unload (60s).
    /// Idempotent when already Hidden, Destroying, or Absent.
    pub fn hide_to_tray(&self, app: &AppHandle) {
        if let Some(win) = app.get_webview_window(MAIN_WINDOW_LABEL) {
            self.record_geometry(&win);
        }

        let schedule = {
            let mut st = self.state.lock().unwrap();
            match st.phase {
                WindowPhase::Absent | WindowPhase::Destroying | WindowPhase::Hidden => None,
                WindowPhase::Visible | WindowPhase::Creating | WindowPhase::AwaitingReady => {
                    st.phase = WindowPhase::Hidden;
                    st.show_intent = ShowIntent::None;
                    st.auto_shown_attempt = None;
                    st.hide_gen += 1;
                    Some((st.window_gen, st.hide_gen))
                }
            }
        };

        if let Some((win_gen, hide_gen)) = schedule {
            if let Some(win) = app.get_webview_window(MAIN_WINDOW_LABEL) {
                let _ = win.hide();
            }
            schedule_unload_timer(app.clone(), win_gen, hide_gen);
        }
    }

    /// Called by React after hydrating UI snapshot & registering event listeners.
    pub fn on_ui_ready(&self, app: &AppHandle) {
        self.complete_ready(app, None, false);
    }

    /// Called by React when an editor modal (Profile/Routes/Settings) opens or closes.
    pub fn set_unload_inhibited(&self, app: &AppHandle, inhibited: bool) {
        let rearm = {
            let mut st = self.state.lock().unwrap();
            let was = st.ui_inhibited;
            st.ui_inhibited = inhibited;
            if was && !inhibited && st.phase == WindowPhase::Hidden {
                st.hide_gen += 1;
                Some((st.window_gen, st.hide_gen))
            } else {
                None
            }
        };

        if let Some((win_gen, hide_gen)) = rearm {
            schedule_unload_timer(app.clone(), win_gen, hide_gen);
        }
    }

    /// Called from `WindowEvent::Destroyed` for the main window.
    pub fn on_window_destroyed(&self, app: &AppHandle) {
        let engine = app.state::<VpnEngine>();
        let recreate = {
            let mut st = self.state.lock().unwrap();
            st.ui_inhibited = false;
            st.hide_gen += 1;

            if st.shutting_down {
                st.phase = WindowPhase::Absent;
                st.show_intent = ShowIntent::None;
                st.auto_shown_attempt = None;
                None
            } else {
                let should_reopen = match st.show_intent {
                    ShowIntent::User => true,
                    ShowIntent::Auth(aid) => {
                        if engine.is_auth_active_for(aid) {
                            true
                        } else if engine.is_error_for(aid) {
                            st.show_intent = ShowIntent::Error(aid);
                            st.auto_shown_attempt = None;
                            true
                        } else {
                            st.show_intent = ShowIntent::None;
                            st.auto_shown_attempt = None;
                            false
                        }
                    }
                    ShowIntent::Error(aid) => {
                        if engine.is_error_for(aid) {
                            true
                        } else {
                            st.show_intent = ShowIntent::None;
                            false
                        }
                    }
                    ShowIntent::None => false,
                };

                if should_reopen {
                    st.phase = WindowPhase::Creating;
                    st.window_gen += 1;
                    st.ready_received = false;
                    Some((st.window_gen, st.saved_geometry))
                } else {
                    st.phase = WindowPhase::Absent;
                    None
                }
            }
        };

        if let Some((gen, geom)) = recreate {
            spawn_create_window(app.clone(), gen, geom);
        }
    }

    fn recover_absent_and_show(
        &self,
        app: &AppHandle,
        intent: ShowIntent,
        auto_attempt: Option<u64>,
    ) {
        let create = {
            let mut st = self.state.lock().unwrap();
            if st.shutting_down {
                return;
            }
            st.phase = WindowPhase::Creating;
            st.window_gen += 1;
            st.ready_received = false;
            st.show_intent = intent;
            if intent == ShowIntent::User {
                st.auto_shown_attempt = None;
            } else {
                st.auto_shown_attempt = auto_attempt;
            }
            (st.window_gen, st.saved_geometry)
        };
        spawn_create_window(app.clone(), create.0, create.1);
    }

    fn on_window_built(&self, app: &AppHandle, target_gen: u64) {
        enum Next {
            CompleteNow,
            WaitWithTimeout,
            Ignore,
        }

        let next = {
            let mut st = self.state.lock().unwrap();
            if st.window_gen != target_gen || st.phase != WindowPhase::Creating {
                Next::Ignore
            } else {
                st.phase = WindowPhase::AwaitingReady;
                st.ui_inhibited = false;
                if st.ready_received {
                    st.ready_received = false;
                    Next::CompleteNow
                } else {
                    Next::WaitWithTimeout
                }
            }
        };

        match next {
            Next::CompleteNow => self.complete_ready(app, Some(target_gen), false),
            Next::WaitWithTimeout => {
                let app_clone = app.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(UI_READY_FALLBACK_TIMEOUT).await;
                    let wm = app_clone.state::<WindowManager>();
                    wm.complete_ready(&app_clone, Some(target_gen), true);
                });
            }
            Next::Ignore => {}
        }
    }

    fn on_window_build_failed(&self, target_gen: u64) {
        let mut st = self.state.lock().unwrap();
        if st.window_gen == target_gen && st.phase == WindowPhase::Creating {
            st.phase = WindowPhase::Absent;
            st.show_intent = ShowIntent::None;
            st.auto_shown_attempt = None;
        }
    }

    fn complete_ready(&self, app: &AppHandle, target_gen: Option<u64>, from_timeout: bool) {
        enum Decision {
            Show { urgent: bool, warn_timeout: bool },
            StayHidden { win_gen: u64, hide_gen: u64 },
        }

        let engine = app.state::<VpnEngine>();
        let decision = {
            let mut st = self.state.lock().unwrap();
            if let Some(tg) = target_gen {
                if st.window_gen != tg {
                    return;
                }
            }

            if st.phase != WindowPhase::AwaitingReady {
                if !from_timeout {
                    if st.phase == WindowPhase::Creating {
                        st.ready_received = true;
                    } else if st.phase == WindowPhase::Visible {
                        // Initial app launch ui_ready
                        st.ui_inhibited = false;
                    }
                }
                return;
            }

            let (should_show, urgent) = match st.show_intent {
                ShowIntent::User => (true, false),
                ShowIntent::Auth(aid) => {
                    if engine.is_auth_active_for(aid) {
                        (true, true)
                    } else if engine.is_error_for(aid) {
                        st.auto_shown_attempt = None;
                        (true, true)
                    } else {
                        st.show_intent = ShowIntent::None;
                        st.auto_shown_attempt = None;
                        (false, false)
                    }
                }
                ShowIntent::Error(aid) => {
                    if engine.is_error_for(aid) {
                        st.auto_shown_attempt = None;
                        (true, true)
                    } else {
                        st.show_intent = ShowIntent::None;
                        (false, false)
                    }
                }
                ShowIntent::None => (false, false),
            };

            if should_show {
                st.phase = WindowPhase::Visible;
                st.show_intent = ShowIntent::None;
                st.hide_gen += 1;
                if !from_timeout {
                    st.ui_inhibited = false;
                }
                Decision::Show {
                    urgent,
                    warn_timeout: from_timeout,
                }
            } else {
                st.phase = WindowPhase::Hidden;
                st.show_intent = ShowIntent::None;
                st.auto_shown_attempt = None;
                st.hide_gen += 1;
                Decision::StayHidden {
                    win_gen: st.window_gen,
                    hide_gen: st.hide_gen,
                }
            }
        };

        match decision {
            Decision::Show {
                urgent,
                warn_timeout,
            } => {
                if warn_timeout {
                    VpnEngine::emit_log(
                        app,
                        "warn",
                        "Таймаут готовности UI (2 с) — окно показано принудительно.",
                    );
                }
                if let Some(win) = app.get_webview_window(MAIN_WINDOW_LABEL) {
                    present_window(&win, urgent);
                }
            }
            Decision::StayHidden { win_gen, hide_gen } => {
                schedule_unload_timer(app.clone(), win_gen, hide_gen);
            }
        }
    }

    fn try_unload_after_grace(&self, app: &AppHandle, target_win_gen: u64, target_hide_gen: u64) {
        let root = storage::portable_root().unwrap_or_else(|_| PathBuf::from("."));
        let cfg = storage::load_config(&root).unwrap_or_default();
        if !cfg.minimize_to_tray_on_close {
            return;
        }

        let engine = app.state::<VpnEngine>();
        let engine_auth_pending = engine.has_active_auth();

        let should_destroy = {
            let mut st = self.state.lock().unwrap();
            if st.shutting_down
                || st.phase != WindowPhase::Hidden
                || st.window_gen != target_win_gen
                || st.hide_gen != target_hide_gen
                || st.ui_inhibited
                || engine_auth_pending
            {
                false
            } else {
                st.phase = WindowPhase::Destroying;
                true
            }
        };

        if should_destroy {
            if let Some(win) = app.get_webview_window(MAIN_WINDOW_LABEL) {
                if win.destroy().is_err() {
                    self.on_window_destroyed(app);
                }
            } else {
                self.on_window_destroyed(app);
            }
        }
    }
}

fn schedule_unload_timer(app: AppHandle, win_gen: u64, hide_gen: u64) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(UNLOAD_GRACE).await;
        let wm = app.state::<WindowManager>();
        wm.try_unload_after_grace(&app, win_gen, hide_gen);
    });
}

/// Spawns main window creation strictly off the synchronous event loop / command thread
/// and outside any `WindowManager` mutex lock (required on Windows to prevent Tauri deadlock).
fn spawn_create_window(app: AppHandle, target_gen: u64, saved_geom: Option<SavedGeometry>) {
    std::thread::spawn(move || {
        let Some(mut win_cfg) = app
            .config()
            .app
            .windows
            .iter()
            .find(|w| w.label == MAIN_WINDOW_LABEL)
            .cloned()
        else {
            VpnEngine::emit_log(
                &app,
                "error",
                "Не найдена конфигурация окна 'main' в tauri.conf.json",
            );
            app.state::<WindowManager>().on_window_build_failed(target_gen);
            return;
        };

        // Create invisible to avoid white flash before React hydrates and calls `ui_ready`
        win_cfg.visible = false;
        if saved_geom.is_some() {
            win_cfg.center = false;
        }

        match WebviewWindowBuilder::from_config(&app, &win_cfg).and_then(|b| b.build()) {
            Ok(win) => {
                if let Some(geom) = saved_geom {
                    apply_saved_geometry(&win, geom);
                }
                app.state::<WindowManager>().on_window_built(&app, target_gen);
            }
            Err(e) => {
                VpnEngine::emit_log(
                    &app,
                    "error",
                    format!("Ошибка создания окна интерфейса: {}", e),
                );
                app.state::<WindowManager>().on_window_build_failed(target_gen);
            }
        }
    });
}

fn present_window(win: &WebviewWindow, urgent: bool) {
    let _ = win.unminimize();
    let _ = win.show();
    if urgent {
        let _ = win.set_always_on_top(true);
        let _ = win.set_focus();
        let _ = win.set_always_on_top(false);
    } else {
        let _ = win.set_focus();
    }
}

fn apply_saved_geometry(win: &WebviewWindow, geom: SavedGeometry) {
    let monitors = win.available_monitors().unwrap_or_default();
    let visible_on_any_monitor = monitors.iter().any(|m| {
        let mp = m.position();
        let ms = m.size();
        rect_intersects_monitor(geom.position, geom.size, *mp, *ms)
    });

    if visible_on_any_monitor {
        let _ = win.set_size(Size::Physical(geom.size));
        let _ = win.set_position(Position::Physical(geom.position));
        if geom.maximized {
            let _ = win.maximize();
        }
    } else {
        let _ = win.center();
    }
}

fn is_valid_normal_geometry(pos: PhysicalPosition<i32>, size: PhysicalSize<u32>) -> bool {
    // Windows reports (-32000, -32000) for minimized windows
    pos.x > -10_000 && pos.y > -10_000 && size.width >= 300 && size.height >= 300
}

fn rect_intersects_monitor(
    win_pos: PhysicalPosition<i32>,
    win_size: PhysicalSize<u32>,
    mon_pos: PhysicalPosition<i32>,
    mon_size: PhysicalSize<u32>,
) -> bool {
    let wx1 = i64::from(win_pos.x);
    let wy1 = i64::from(win_pos.y);
    let wx2 = wx1 + i64::from(win_size.width);
    let wy2 = wy1 + i64::from(win_size.height);

    let mx1 = i64::from(mon_pos.x);
    let my1 = i64::from(mon_pos.y);
    let mx2 = mx1 + i64::from(mon_size.width);
    let my2 = my1 + i64::from(mon_size.height);

    // Require at least 80px overlap so the titlebar remains reachable
    let overlap_x = (wx2.min(mx2) - wx1.max(mx1)).max(0);
    let overlap_y = (wy2.min(my2) - wy1.max(my1)).max(0);
    overlap_x >= 80 && overlap_y >= 80
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_minimized_windows_sentinel_geometry() {
        assert!(!is_valid_normal_geometry(
            PhysicalPosition::new(-32000, -32000),
            PhysicalSize::new(560, 680)
        ));
        assert!(!is_valid_normal_geometry(
            PhysicalPosition::new(100, 100),
            PhysicalSize::new(0, 0)
        ));
        assert!(is_valid_normal_geometry(
            PhysicalPosition::new(200, 150),
            PhysicalSize::new(560, 680)
        ));
    }

    #[test]
    fn checks_monitor_intersection_for_restored_window() {
        let mon_pos = PhysicalPosition::new(0, 0);
        let mon_size = PhysicalSize::new(1920, 1080);

        assert!(rect_intersects_monitor(
            PhysicalPosition::new(200, 150),
            PhysicalSize::new(560, 680),
            mon_pos,
            mon_size
        ));
        // Completely off disconnected second monitor
        assert!(!rect_intersects_monitor(
            PhysicalPosition::new(2200, 150),
            PhysicalSize::new(560, 680),
            mon_pos,
            mon_size
        ));
    }
}
