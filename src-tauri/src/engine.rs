use crate::certs;
use crate::credman::{self, SecretKind};
use crate::mfa_parser::{
    extract_vpn_ip_from_line, is_tunnel_connected_line, strip_ansi, PromptDetector, PromptKind,
};
use crate::models::{
    ClientCertMode, ConnectionSnapshot, ConnectionStatus, LogEvent, MfaPromptEvent,
    OpenConnectCheckResult, Profile, UiSnapshot,
};
use crate::storage;
use crate::tray;
use crate::vpnc_script;
use crate::window_manager::WindowManager;
use anyhow::{anyhow, Context, Result};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use uuid::Uuid;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

struct TempSessionDir {
    dir: PathBuf,
    secret_files: Vec<PathBuf>,
}

impl TempSessionDir {
    fn create(session_id: &str) -> Result<Self> {
        let dir = std::env::temp_dir().join(format!("openconnect-tray-{}", session_id));
        fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            secret_files: Vec::new(),
        })
    }

    fn write_file(&mut self, name: &str, content: &str, is_secret: bool) -> Result<PathBuf> {
        let path = self.dir.join(name);
        fs::write(&path, content)?;
        if is_secret {
            self.secret_files.push(path.clone());
        }
        Ok(path)
    }

    fn cleanup(&self) {
        for f in &self.secret_files {
            if let Ok(meta) = fs::metadata(f) {
                let len = meta.len() as usize;
                let _ = fs::write(f, vec![0u8; len.min(65536)]);
            }
            let _ = fs::remove_file(f);
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Drop for TempSessionDir {
    fn drop(&mut self) {
        self.cleanup();
    }
}

const MAX_LOG_RING: usize = 600;

struct ActivePty {
    writer: Box<dyn Write + Send>,
    _master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    attempt_id: u64,
    stopping: bool,
}

struct LogBuffer {
    next_seq: u64,
    entries: VecDeque<LogEvent>,
}

impl LogBuffer {
    fn new() -> Self {
        let mut buf = Self {
            next_seq: 0,
            entries: VecDeque::with_capacity(MAX_LOG_RING),
        };
        buf.push("", "info", "Ready.".to_string());
        buf.push("", "info", "VPN engine: OpenConnect CLI".to_string());
        buf.push("", "info", "Waiting for connection...".to_string());
        buf
    }

    fn push(&mut self, timestamp: &str, level: &str, message: String) -> LogEvent {
        self.next_seq += 1;
        let ev = LogEvent {
            seq: self.next_seq,
            timestamp: timestamp.to_string(),
            level: level.to_string(),
            message,
        };
        if self.entries.len() >= MAX_LOG_RING {
            self.entries.pop_front();
        }
        self.entries.push_back(ev.clone());
        ev
    }

    /// Clears buffered UI logs while preserving monotonic `next_seq` so late events
    /// with older sequence numbers can never resurrect cleared lines.
    fn clear(&mut self) -> u64 {
        self.entries.clear();
        self.next_seq
    }

    fn snapshot(&self) -> (u64, Vec<LogEvent>) {
        (self.next_seq, self.entries.iter().cloned().collect())
    }
}

pub struct VpnEngine {
    snapshot: Arc<Mutex<ConnectionSnapshot>>,
    pending_prompt: Arc<Mutex<Option<MfaPromptEvent>>>,
    active: Arc<Mutex<Option<ActivePty>>>,
    logs: Mutex<LogBuffer>,
    attempt_counter: AtomicU64,
}

static LOG_FILE: OnceLock<Mutex<Option<File>>> = OnceLock::new();

impl VpnEngine {
    pub fn new() -> Self {
        Self {
            snapshot: Arc::new(Mutex::new(ConnectionSnapshot::default())),
            pending_prompt: Arc::new(Mutex::new(None)),
            active: Arc::new(Mutex::new(None)),
            logs: Mutex::new(LogBuffer::new()),
            attempt_counter: AtomicU64::new(0),
        }
    }

    /// Initializes (truncates) `connection.log` in the portable root directory on app startup.
    pub fn init_log_file(root: &Path) {
        let log_path = storage::connection_log_path(root);
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&log_path)
            .ok()
            .map(|mut f| {
                let header = format!(
                    "=== OpenConnect Tray started at {} ===\r\n",
                    chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
                );
                let _ = f.write_all(header.as_bytes());
                let _ = f.flush();
                f
            });

        let lock = LOG_FILE.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = lock.lock() {
            *guard = file;
        }
    }

    pub fn snapshot(&self) -> ConnectionSnapshot {
        self.snapshot.lock().unwrap().clone()
    }

    pub fn ui_snapshot(&self) -> UiSnapshot {
        let connection = self.snapshot.lock().unwrap().clone();
        let pending_prompt = self.pending_prompt.lock().unwrap().clone();
        let (last_log_seq, logs) = self.logs.lock().unwrap().snapshot();
        UiSnapshot {
            last_log_seq,
            connection,
            pending_prompt,
            logs,
        }
    }

    pub fn has_active_auth(&self) -> bool {
        let snap = self.snapshot.lock().unwrap();
        let has_prompt = self.pending_prompt.lock().unwrap().is_some();
        snap.status == ConnectionStatus::WaitingMfa || snap.awaiting_confirmation || has_prompt
    }

    pub fn is_auth_active_for(&self, attempt_id: u64) -> bool {
        let snap = self.snapshot.lock().unwrap();
        if snap.attempt_id != attempt_id {
            return false;
        }
        let has_prompt = self.pending_prompt.lock().unwrap().is_some();
        snap.status == ConnectionStatus::WaitingMfa || snap.awaiting_confirmation || has_prompt
    }

    pub fn is_error_for(&self, attempt_id: u64) -> bool {
        let snap = self.snapshot.lock().unwrap();
        snap.attempt_id == attempt_id && snap.status == ConnectionStatus::Error
    }

    pub fn clear_logs(&self, app: &AppHandle) -> u64 {
        let cleared_seq = self.logs.lock().unwrap().clear();
        let _ = app.emit("vpn-logs-cleared", cleared_seq);
        cleared_seq
    }

    pub fn emit_log(app: &AppHandle, level: &str, message: impl Into<String>) {
        let ts = chrono::Local::now().format("%H:%M:%S").to_string();
        let msg = message.into();

        if let Some(lock) = LOG_FILE.get() {
            if let Ok(mut guard) = lock.lock() {
                if let Some(file) = guard.as_mut() {
                    let line = format!("[{}] [{}] {}\r\n", ts, level.to_uppercase(), msg);
                    let _ = file.write_all(line.as_bytes());
                    let _ = file.flush();
                }
            }
        }

        let ev = if let Some(engine) = app.try_state::<VpnEngine>() {
            engine.logs.lock().unwrap().push(&ts, level, msg)
        } else {
            LogEvent {
                seq: 0,
                timestamp: ts,
                level: level.to_string(),
                message: msg,
            }
        };
        let _ = app.emit("vpn-log", ev);
    }

    fn update_snapshot(&self, app: &AppHandle, mutator: impl FnOnce(&mut ConnectionSnapshot)) {
        let snap = {
            let mut guard = self.snapshot.lock().unwrap();
            mutator(&mut guard);
            guard.clone()
        };
        let _ = app.emit("vpn-status", &snap);
        tray::update_tray_status(
            app,
            snap.status,
            snap.profile_id.as_deref(),
            snap.awaiting_confirmation,
        );
    }

    pub fn check_openconnect(&self, root: &Path, path_override: Option<&str>) -> OpenConnectCheckResult {
        let resolved = match path_override {
            Some(p) if !p.trim().is_empty() => {
                let pb = PathBuf::from(p.trim());
                if pb.is_absolute() {
                    pb
                } else {
                    root.join(pb)
                }
            }
            _ => {
                let cfg = storage::load_config(root).unwrap_or_default();
                storage::resolve_openconnect_path(root, &cfg)
            }
        };

        let resolved_str = resolved.to_string_lossy().to_string();
        if !resolved.exists() {
            return OpenConnectCheckResult {
                resolved_path: resolved_str,
                exists: false,
                version_line: None,
                error: Some("Файл openconnect.exe не найден по указанному пути".to_string()),
            };
        }

        let mut cmd = Command::new(&resolved);
        cmd.arg("--version");
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        match cmd.output() {
            Ok(out) => {
                let text = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                let first_line = text
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .map(|l| l.trim().to_string());
                OpenConnectCheckResult {
                    resolved_path: resolved_str,
                    exists: true,
                    version_line: first_line,
                    error: None,
                }
            }
            Err(e) => OpenConnectCheckResult {
                resolved_path: resolved_str,
                exists: true,
                version_line: None,
                error: Some(format!("Ошибка запуска openconnect.exe: {}", e)),
            },
        }
    }

    pub fn connect(&self, app: AppHandle, root: PathBuf, profile_id: String) -> Result<()> {
        {
            let guard = self.active.lock().unwrap();
            if guard.is_some() {
                return Err(anyhow!("Подключение уже активно"));
            }
        }

        let cfg = storage::load_config(&root)?;
        let oc_path = storage::resolve_openconnect_path(&root, &cfg);
        if !oc_path.exists() {
            return Err(anyhow!(
                "openconnect.exe не найден: {}. Укажите путь в настройках или положите клиент в папку cli/",
                oc_path.display()
            ));
        }

        let profile = storage::load_profile(&root, &profile_id)?;
        if profile.server_url.trim().is_empty() {
            return Err(anyhow!("В профиле не указан URL VPN-сервера"));
        }

        let session_id = Uuid::new_v4().to_string().chars().take(8).collect::<String>();
        let mut temp_dir = TempSessionDir::create(&session_id)?;

        // Only pass our custom --script (as JScript .js for Windows Script Host / cscript.exe)
        // when custom routing (AllowedOnly) or Split DNS (NRPT) is requested.
        // In Server routing mode without Split DNS, let openconnect.exe use its own built-in script.
        let needs_custom_script =
            profile.routing_mode == crate::models::RoutingMode::AllowedOnly || profile.split_dns;
        let self_exe = std::env::current_exe().context("failed to get current_exe")?;
        let custom_script_path = if needs_custom_script {
            let script_js_content = r#"var sh = WScript.CreateObject("WScript.Shell");
var env = sh.Environment("PROCESS");
var exe = env("OCGUI_EXE");
var exec = sh.Exec('"' + exe + '" --vpnc-script-helper');
while (exec.Status === 0) {
    while (!exec.StdOut.AtEndOfStream) { WScript.StdOut.WriteLine(exec.StdOut.ReadLine()); }
    while (!exec.StdErr.AtEndOfStream) { WScript.StdErr.WriteLine(exec.StdErr.ReadLine()); }
    WScript.Sleep(25);
}
while (!exec.StdOut.AtEndOfStream) { WScript.StdOut.WriteLine(exec.StdOut.ReadLine()); }
while (!exec.StdErr.AtEndOfStream) { WScript.StdErr.WriteLine(exec.StdErr.ReadLine()); }
WScript.Quit(exec.ExitCode);
"#;
            Some(temp_dir.write_file("vpnc-script.js", script_js_content, false)?)
        } else {
            None
        };

        // Build CLI arguments
        let mut args: Vec<String> = Vec::new();
        let proto = if profile.protocol.trim().is_empty() {
            "anyconnect"
        } else {
            profile.protocol.trim()
        };
        args.push(format!("--protocol={}", proto));

        // Prepare client certificates (PFX extraction or Plan B PEM)
        let key_password = credman::get_secret(&profile.id, SecretKind::KeyPassword)
            .ok()
            .flatten()
            .unwrap_or_default();
        let vpn_password = credman::get_secret(&profile.id, SecretKind::VpnPassword)
            .ok()
            .flatten()
            .unwrap_or_default();

        match profile.client_cert_mode {
            ClientCertMode::None => {}
            ClientCertMode::Pfx => {
                let pfx_path = storage::resolve_profile_file(&root, &profile.id, &profile.pfx_path)
                    .ok_or_else(|| anyhow!("Не указан файл PFX"))?;
                if !pfx_path.exists() {
                    return Err(anyhow!("Файл PFX не найден: {}", pfx_path.display()));
                }
                if profile.pfx_extract_to_temp_pem {
                    let bytes = fs::read(&pfx_path)
                        .with_context(|| format!("чтение PFX {}", pfx_path.display()))?;
                    let extracted = certs::extract_pfx_to_pem(&bytes, &key_password)?;
                    Self::emit_log(
                        &app,
                        "info",
                        format!(
                            "PFX расшифрован в защищённые временные PEM ({} серт. в цепочке)",
                            extracted.cert_count
                        ),
                    );
                    let cert_tmp =
                        temp_dir.write_file("client-fullchain.pem", &extracted.fullchain_pem, false)?;
                    let key_tmp =
                        temp_dir.write_file("client.key", &extracted.private_key_pem, true)?;
                    args.push(format!("--certificate={}", cert_tmp.display()));
                    args.push(format!("--sslkey={}", key_tmp.display()));
                } else {
                    args.push(format!("--certificate={}", pfx_path.display()));
                }
            }
            ClientCertMode::Pem => {
                let cert_path =
                    storage::resolve_profile_file(&root, &profile.id, &profile.pem_cert_path)
                        .ok_or_else(|| anyhow!("Не указан файл клиентского PEM-сертификата"))?;
                if !cert_path.exists() {
                    return Err(anyhow!("Клиентский PEM не найден: {}", cert_path.display()));
                }

                // If user supplied separate client CA chain, merge into temporary fullchain PEM
                if let Some(client_ca) =
                    storage::resolve_profile_file(&root, &profile.id, &profile.pem_client_ca_path)
                {
                    if client_ca.exists() {
                        let mut merged = fs::read_to_string(&cert_path)?;
                        if !merged.ends_with('\n') {
                            merged.push('\n');
                        }
                        merged.push_str(&fs::read_to_string(&client_ca)?);
                        let merged_path =
                            temp_dir.write_file("client-fullchain.pem", &merged, false)?;
                        args.push(format!("--certificate={}", merged_path.display()));
                    } else {
                        args.push(format!("--certificate={}", cert_path.display()));
                    }
                } else {
                    args.push(format!("--certificate={}", cert_path.display()));
                }

                if let Some(key_path) =
                    storage::resolve_profile_file(&root, &profile.id, &profile.pem_key_path)
                {
                    if !key_path.exists() {
                        return Err(anyhow!("Ключ PEM не найден: {}", key_path.display()));
                    }
                    args.push(format!("--sslkey={}", key_path.display()));
                }
            }
        }

        // Server CA & trust flags
        if let Some(ca_path) =
            storage::resolve_profile_file(&root, &profile.id, &profile.ca_file_path)
        {
            if !ca_path.exists() {
                return Err(anyhow!("CA bundle не найден: {}", ca_path.display()));
            }
            args.push(format!("--cafile={}", ca_path.display()));
        }

        if profile.no_system_trust {
            args.push("--no-system-trust".to_string());
        }

        if !profile.server_cert_pin.trim().is_empty() {
            args.push(format!("--servercert={}", profile.server_cert_pin.trim()));
        }

        if !profile.authgroup.trim().is_empty() {
            args.push(format!("--authgroup={}", profile.authgroup.trim()));
        }

        if !profile.username.trim().is_empty() {
            args.push(format!("--user={}", profile.username.trim()));
        }

        if let Some(script_path) = &custom_script_path {
            args.push(format!("--script={}", script_path.display()));
        }

        if cfg.verbose_logging {
            args.push("-vvvv".to_string());
        }

        // Parse optional extra CLI arguments (simple whitespace/quote splitter)
        for tok in split_shell_args(&profile.extra_args) {
            args.push(tok);
        }

        args.push(profile.server_url.trim().to_string());

        let command_preview = build_command_preview(&oc_path, &args);

        // Spawn inside Windows ConPTY
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: 40,
                cols: 140,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| anyhow!("Не удалось создать ConPTY: {}", e))?;

        let mut cmd = CommandBuilder::new(&oc_path);
        for a in &args {
            cmd.arg(a);
        }
        if let Some(oc_dir) = oc_path.parent() {
            cmd.cwd(oc_dir);
        }
        cmd.env("OCGUI_ROOT", root.to_string_lossy().to_string());
        cmd.env("OCGUI_PROFILE_ID", &profile.id);
        cmd.env("OCGUI_SESSION_ID", &session_id);
        cmd.env("OCGUI_EXE", self_exe.to_string_lossy().to_string());

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| anyhow!("Не удалось запустить openconnect.exe: {}", e))?;
        drop(pair.slave);

        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| anyhow!("ConPTY reader error: {}", e))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| anyhow!("ConPTY writer error: {}", e))?;

        let attempt_id = self.attempt_counter.fetch_add(1, Ordering::SeqCst) + 1;

        {
            let mut active_guard = self.active.lock().unwrap();
            *active_guard = Some(ActivePty {
                writer,
                _master: pair.master,
                child,
                attempt_id,
                stopping: false,
            });
            *self.pending_prompt.lock().unwrap() = None;
        }
        let _ = app.emit("mfa-clear", ());

        self.update_snapshot(&app, |s| {
            s.status = ConnectionStatus::Connecting;
            s.profile_id = Some(profile.id.clone());
            s.vpn_ip = None;
            s.connected_at_ms = None;
            s.last_error = None;
            s.command_preview = Some(command_preview.clone());
            s.status_detail = None;
            s.awaiting_confirmation = false;
            s.attempt_id = attempt_id;
        });

        Self::emit_log(&app, "info", format!("Запуск: {}", command_preview));

        // Spawn reader/pump thread
        let snapshot_ref = self.snapshot.clone();
        let pending_prompt_ref = self.pending_prompt.clone();
        let active_ref = self.active.clone();
        let app_clone = app.clone();
        let root_clone = root.clone();

        std::thread::spawn(move || {
            run_pty_loop(
                app_clone,
                root_clone,
                profile,
                attempt_id,
                vpn_password,
                key_password,
                reader,
                snapshot_ref,
                pending_prompt_ref,
                active_ref,
                temp_dir,
            );
        });

        Ok(())
    }

    pub fn submit_mfa_response(
        &self,
        app: &AppHandle,
        root: &Path,
        prompt_id: &str,
        response: &str,
        remember_choice: bool,
    ) -> Result<()> {
        let matched_choice = {
            // Lock ordering: always lock `active` before `pending_prompt`
            let mut active_guard = self.active.lock().unwrap();
            let active = active_guard
                .as_mut()
                .ok_or_else(|| anyhow!("Нет активной сессии OpenConnect"))?;

            let mut prompt_guard = self.pending_prompt.lock().unwrap();
            let pending = validate_mfa_submission(prompt_guard.as_ref(), prompt_id)?;

            let matched = pending
                .choices
                .iter()
                .find(|c| {
                    c.value == response.trim() || c.label.eq_ignore_ascii_case(response.trim())
                })
                .cloned();

            // Write to ConPTY before clearing pending prompt so a write error does not drop it
            active
                .writer
                .write_all(format!("{}\r\n", response).as_bytes())
                .context("ошибка записи ответа в ConPTY")?;
            active.writer.flush().context("ошибка flush ConPTY")?;

            *prompt_guard = None;
            matched
        };

        let _ = app.emit("mfa-clear", ());

        // Optionally persist the selected MFA factor choice into profile.json
        if remember_choice && !response.trim().is_empty() {
            if let Some(pid) = self.snapshot().profile_id {
                if let Ok(mut prof) = storage::load_profile(root, &pid) {
                    prof.preferred_mfa_choice = response.trim().to_string();
                    if storage::save_profile(root, &prof).is_ok() {
                        Self::emit_log(
                            app,
                            "info",
                            format!(
                                "Выбор MFA '{}' сохранён в профиле для следующих подключений.",
                                prof.preferred_mfa_choice
                            ),
                        );
                        let _ = app.emit("profiles-updated", &pid);
                    }
                }
            }
        }

        let detail = match &matched_choice {
            Some(ch) => {
                Self::emit_log(
                    app,
                    "info",
                    format!("Выбран фактор '{}'. Ожидание ответа сервера...", ch.label),
                );
                Some("Ожидание ответа сервера...".to_string())
            }
            None => {
                Self::emit_log(app, "info", "Ответ MFA отправлен. Ожидание ответа сервера...");
                Some("Ожидание ответа сервера...".to_string())
            }
        };

        self.update_snapshot(app, |s| {
            if s.status == ConnectionStatus::WaitingMfa {
                s.status = ConnectionStatus::Connecting;
            }
            s.status_detail = detail;
            s.awaiting_confirmation = false;
        });
        Ok(())
    }

    pub fn send_raw_input(&self, text: &str) -> Result<()> {
        let mut guard = self.active.lock().unwrap();
        let active = guard
            .as_mut()
            .ok_or_else(|| anyhow!("Нет активной сессии OpenConnect"))?;
        active
            .writer
            .write_all(format!("{}\r\n", text).as_bytes())
            .context("ошибка записи в ConPTY")?;
        let _ = active.writer.flush();
        Ok(())
    }

    pub fn disconnect(&self, app: &AppHandle, root: &Path) -> Result<()> {
        let (should_wait, stopped_attempt_id) = {
            let mut guard = self.active.lock().unwrap();
            *self.pending_prompt.lock().unwrap() = None;
            if let Some(active) = guard.as_mut() {
                active.stopping = true;
                let aid = active.attempt_id;
                // Send Ctrl+C to let OpenConnect run its clean logout + vpnc-script disconnect
                let _ = active.writer.write_all(&[0x03]);
                let _ = active.writer.flush();
                (true, Some(aid))
            } else {
                (false, None)
            }
        };

        if should_wait {
            self.update_snapshot(app, |s| {
                s.status = ConnectionStatus::Disconnecting;
                s.status_detail = None;
                s.awaiting_confirmation = false;
            });
            Self::emit_log(
                app,
                "info",
                "Отключение VPN (ожидание корректного завершения OpenConnect)...",
            );

            // Wait up to 3.0s for OpenConnect to exit cleanly; run_pty_loop detects exit via try_wait()
            let deadline = Instant::now() + Duration::from_millis(3000);
            while Instant::now() < deadline {
                let done = {
                    let mut guard = self.active.lock().unwrap();
                    match guard.as_mut() {
                        None => true,
                        Some(active) => matches!(active.child.try_wait(), Ok(Some(_))),
                    }
                };
                if done {
                    break;
                }
                std::thread::sleep(Duration::from_millis(80));
            }

            // Force-kill if still alive and drop MasterPty so ConPTY reader unblocks immediately
            let force_taken = {
                let mut guard = self.active.lock().unwrap();
                if let Some(mut active) = guard.take() {
                    if !matches!(active.child.try_wait(), Ok(Some(_))) {
                        let _ = active.child.kill();
                        let _ = active.child.wait();
                    }
                    drop(active);
                    true
                } else {
                    false
                }
            };

            // Give run_pty_loop a brief moment to drain final lines if it still owns cleanup
            if !force_taken {
                let wait_end = Instant::now() + Duration::from_millis(500);
                while Instant::now() < wait_end {
                    if self.snapshot().status != ConnectionStatus::Disconnecting {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }

        // Always perform safety-net rollback of routes and NRPT rules
        let rollback_logs = vpnc_script::rollback_active_session(root);
        for msg in rollback_logs {
            Self::emit_log(app, "info", msg);
        }

        *self.pending_prompt.lock().unwrap() = None;
        let _ = app.emit("mfa-clear", ());

        // Ensure UI never remains stuck in Disconnecting
        let cur = self.snapshot().status;
        if cur != ConnectionStatus::Disconnected && cur != ConnectionStatus::Error {
            self.update_snapshot(app, |s| {
                s.status = ConnectionStatus::Disconnected;
                s.vpn_ip = None;
                s.connected_at_ms = None;
                s.last_error = None;
                s.status_detail = None;
                s.awaiting_confirmation = false;
            });
        }

        if let Some(aid) = stopped_attempt_id {
            if let Some(wm) = app.try_state::<WindowManager>() {
                wm.on_auth_ended(app, aid);
            }
        }

        Ok(())
    }
}

fn validate_mfa_submission<'a>(
    pending: Option<&'a MfaPromptEvent>,
    prompt_id: &str,
) -> Result<&'a MfaPromptEvent> {
    let trimmed_id = prompt_id.trim();
    if trimmed_id.is_empty() {
        return Err(anyhow!("Не указан идентификатор запроса MFA"));
    }
    let Some(prompt) = pending else {
        return Err(anyhow!("Нет активного запроса MFA (возможно, ответ уже отправлен)"));
    };
    if prompt.prompt_id != trimmed_id {
        return Err(anyhow!("Устаревший запрос MFA"));
    }
    Ok(prompt)
}

#[allow(clippy::too_many_arguments)]
fn run_pty_loop(
    app: AppHandle,
    root: PathBuf,
    profile: Profile,
    attempt_id: u64,
    vpn_password: String,
    key_password: String,
    mut reader: Box<dyn Read + Send>,
    snapshot_ref: Arc<Mutex<ConnectionSnapshot>>,
    pending_prompt_ref: Arc<Mutex<Option<MfaPromptEvent>>>,
    active_ref: Arc<Mutex<Option<ActivePty>>>,
    temp_dir: TempSessionDir,
) {
    // Channel to separate blocking ConPTY read from idle prompt timeout detection
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    let mut detector = PromptDetector::new();
    let mut auto_sent_user = false;
    let mut auto_sent_vpn_pass = false;
    let mut auto_sent_key_pass = false;
    let mut auto_sent_mfa_choice = false;
    let mut last_error_line: Option<String> = None;
    let mut exited_code: Option<u32> = None;
    let mut was_stopping_flag = false;
    let mut pending_post_since: Option<Instant> = None;
    let mut push_wait_notified = false;

    let process_chunk = |bytes: &[u8],
                         detector: &mut PromptDetector,
                         last_error_line: &mut Option<String>,
                         auto_sent_user: &mut bool,
                         auto_sent_vpn_pass: &mut bool,
                         auto_sent_key_pass: &mut bool,
                         auto_sent_mfa_choice: &mut bool,
                         pending_post_since: &mut Option<Instant>,
                         push_wait_notified: &mut bool,
                         allow_prompts: bool| {
        let decoded = decode_console_bytes(bytes);
        let clean = strip_ansi(&decoded);
        let completed_lines = detector.push_text(&clean);

        for line in completed_lines {
            let level = classify_log_level(&line);
            if level == "error" {
                *last_error_line = Some(line.clone());
            }
            VpnEngine::emit_log(&app, level, &line);

            let trimmed = line.trim();
            if trimmed.starts_with("POST https://") || trimmed.starts_with("POST http://") {
                let was_notified = *push_wait_notified;
                *pending_post_since = Some(Instant::now());
                *push_wait_notified = false;
                if was_notified {
                    update_snap_direct(&app, &snapshot_ref, |s| {
                        s.awaiting_confirmation = false;
                        if s.status == ConnectionStatus::Connecting {
                            s.status_detail = None;
                        }
                    });
                }
            } else if trimmed.starts_with("Got HTTP response:")
                || trimmed.starts_with("Got CONNECT response:")
                || trimmed.starts_with("HTTP/")
                || is_tunnel_connected_line(trimmed)
            {
                let was_notified = *push_wait_notified;
                *pending_post_since = None;
                *push_wait_notified = false;
                if was_notified && !is_tunnel_connected_line(trimmed) {
                    update_snap_direct(&app, &snapshot_ref, |s| {
                        s.awaiting_confirmation = false;
                        if s.status == ConnectionStatus::Connecting {
                            s.status_detail = None;
                        }
                    });
                }
            }

            if let Some(ip) = extract_vpn_ip_from_line(&line) {
                update_snap_direct(&app, &snapshot_ref, |s| {
                    s.vpn_ip = Some(ip);
                });
            }
            if trimmed.contains("Failed to spawn script")
                || (trimmed.starts_with("Script '") && trimmed.contains("returned error"))
            {
                *pending_prompt_ref.lock().unwrap() = None;
                let _ = app.emit("mfa-clear", ());
                update_snap_direct(&app, &snapshot_ref, |s| {
                    s.status = ConnectionStatus::Error;
                    s.last_error = Some(trimmed.to_string());
                    s.status_detail = None;
                    s.awaiting_confirmation = false;
                });
                if let Some(wm) = app.try_state::<WindowManager>() {
                    wm.on_auth_error(&app, attempt_id);
                }
            } else if is_tunnel_connected_line(&line) {
                let mut became_connected = false;
                *pending_prompt_ref.lock().unwrap() = None;
                let _ = app.emit("mfa-clear", ());
                update_snap_direct(&app, &snapshot_ref, |s| {
                    if s.status != ConnectionStatus::Connected && s.status != ConnectionStatus::Error {
                        s.status = ConnectionStatus::Connected;
                        s.connected_at_ms = Some(chrono::Utc::now().timestamp_millis());
                        s.status_detail = None;
                        s.awaiting_confirmation = false;
                        became_connected = true;
                    }
                });
                if became_connected {
                    if let Some(wm) = app.try_state::<WindowManager>() {
                        wm.on_auth_connected(&app, attempt_id);
                    }
                }
            }
        }

        if allow_prompts {
            if let Some(prompt) = detector.check_prompt(false) {
                *pending_post_since = None;
                *push_wait_notified = false;
                handle_detected_prompt(
                    &app,
                    &profile,
                    attempt_id,
                    &vpn_password,
                    &key_password,
                    auto_sent_user,
                    auto_sent_vpn_pass,
                    auto_sent_key_pass,
                    auto_sent_mfa_choice,
                    detector,
                    &snapshot_ref,
                    &pending_prompt_ref,
                    &active_ref,
                    prompt,
                );
            }
        }
    };

    loop {
        // Check if child exited (ConPTY on Windows does not send EOF while MasterPty is held!)
        let child_done = {
            let mut guard = active_ref.lock().unwrap();
            match guard.as_mut() {
                None => {
                    was_stopping_flag = true;
                    true
                }
                Some(active) => {
                    if active.stopping {
                        was_stopping_flag = true;
                    }
                    match active.child.try_wait() {
                        Ok(Some(status)) => {
                            exited_code = Some(status.exit_code());
                            true
                        }
                        _ => false,
                    }
                }
            }
        };

        if child_done {
            // Drain any remaining bytes produced right before exit
            let drain_deadline = Instant::now() + Duration::from_millis(120);
            while Instant::now() < drain_deadline {
                match rx.recv_timeout(Duration::from_millis(30)) {
                    Ok(bytes) => process_chunk(
                        &bytes,
                        &mut detector,
                        &mut last_error_line,
                        &mut auto_sent_user,
                        &mut auto_sent_vpn_pass,
                        &mut auto_sent_key_pass,
                        &mut auto_sent_mfa_choice,
                        &mut pending_post_since,
                        &mut push_wait_notified,
                        false,
                    ),
                    Err(_) => break,
                }
            }
            break;
        }

        match rx.recv_timeout(Duration::from_millis(150)) {
            Ok(bytes) => {
                process_chunk(
                    &bytes,
                    &mut detector,
                    &mut last_error_line,
                    &mut auto_sent_user,
                    &mut auto_sent_vpn_pass,
                    &mut auto_sent_key_pass,
                    &mut auto_sent_mfa_choice,
                    &mut pending_post_since,
                    &mut push_wait_notified,
                    !was_stopping_flag,
                );
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if !was_stopping_flag {
                    if let Some(prompt) = detector.check_prompt(true) {
                        pending_post_since = None;
                        push_wait_notified = false;
                        handle_detected_prompt(
                            &app,
                            &profile,
                            attempt_id,
                            &vpn_password,
                            &key_password,
                            &mut auto_sent_user,
                            &mut auto_sent_vpn_pass,
                            &mut auto_sent_key_pass,
                            &mut auto_sent_mfa_choice,
                            &mut detector,
                            &snapshot_ref,
                            &pending_prompt_ref,
                            &active_ref,
                            prompt,
                        );
                    } else {
                        if pending_post_since.is_none() {
                            let awaiting_srv = snapshot_ref
                                .lock()
                                .unwrap()
                                .status_detail
                                .as_deref()
                                == Some("Ожидание ответа сервера...");
                            if awaiting_srv {
                                pending_post_since = Some(Instant::now());
                            }
                        }
                        if let Some(since) = pending_post_since {
                            // Server is holding the POST connection open without sending HTTP 200 yet
                            // => waiting for out-of-band confirmation (e.g. Push in Authenticator)
                            if !push_wait_notified && since.elapsed() >= Duration::from_millis(1200) {
                                push_wait_notified = true;
                                VpnEngine::emit_log(
                                    &app,
                                    "warn",
                                    "Сервер ожидает подтверждения (нажмите кнопку в аутентификаторе)...",
                                );
                                update_snap_direct(&app, &snapshot_ref, |s| {
                                    if s.status == ConnectionStatus::Connecting {
                                        s.status_detail = Some(
                                            "Ожидание подтверждения в аутентификаторе...".to_string(),
                                        );
                                        s.awaiting_confirmation = true;
                                    }
                                });
                                if let Some(wm) = app.try_state::<WindowManager>() {
                                    wm.show_for_auth(&app, attempt_id);
                                }
                            }
                        }
                    }
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                break;
            }
        }
    }

    // Reap child process and drop MasterPty (closing ConPTY unblocks the reader thread cleanly)
    let (was_stopping, exit_code) = {
        let mut guard = active_ref.lock().unwrap();
        if let Some(mut active) = guard.take() {
            let stopping = active.stopping || was_stopping_flag;
            let code = exited_code.or_else(|| active.child.wait().ok().map(|s| s.exit_code()));
            drop(active);
            (stopping, code)
        } else {
            (true, exited_code)
        }
    };

    // Zeroize & delete temp files (private keys, vpnc-script wrapper)
    drop(temp_dir);

    // Safety-net rollback in case OpenConnect crashed before running disconnect script
    let rollback_logs = vpnc_script::rollback_active_session(&root);
    for l in rollback_logs {
        VpnEngine::emit_log(&app, "info", l);
    }

    *pending_prompt_ref.lock().unwrap() = None;
    let _ = app.emit("mfa-clear", ());

    if was_stopping || exit_code == Some(0) {
        VpnEngine::emit_log(&app, "info", "VPN отключён. Маршруты и DNS восстановлены.");
        update_snap_direct(&app, &snapshot_ref, |s| {
            s.status = ConnectionStatus::Disconnected;
            s.vpn_ip = None;
            s.connected_at_ms = None;
            s.last_error = None;
            s.status_detail = None;
            s.awaiting_confirmation = false;
        });
        if let Some(wm) = app.try_state::<WindowManager>() {
            wm.on_auth_ended(&app, attempt_id);
        }
    } else {
        let msg = last_error_line.unwrap_or_else(|| {
            format!(
                "OpenConnect завершился неожиданно (код {:?})",
                exit_code
            )
        });
        VpnEngine::emit_log(&app, "error", &msg);
        update_snap_direct(&app, &snapshot_ref, |s| {
            s.status = ConnectionStatus::Error;
            s.vpn_ip = None;
            s.connected_at_ms = None;
            s.last_error = Some(msg);
            s.status_detail = None;
            s.awaiting_confirmation = false;
        });
        if let Some(wm) = app.try_state::<WindowManager>() {
            wm.on_auth_error(&app, attempt_id);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_detected_prompt(
    app: &AppHandle,
    profile: &Profile,
    attempt_id: u64,
    vpn_password: &str,
    key_password: &str,
    auto_sent_user: &mut bool,
    auto_sent_vpn_pass: &mut bool,
    auto_sent_key_pass: &mut bool,
    auto_sent_mfa_choice: &mut bool,
    detector: &mut PromptDetector,
    snapshot_ref: &Arc<Mutex<ConnectionSnapshot>>,
    pending_prompt_ref: &Arc<Mutex<Option<MfaPromptEvent>>>,
    active_ref: &Arc<Mutex<Option<ActivePty>>>,
    prompt: crate::mfa_parser::DetectedPrompt,
) {
    // 1. Try automatic submission of saved MFA choice (once per connection attempt)
    if prompt.kind == PromptKind::Mfa
        && !prompt.event.choices.is_empty()
        && !*auto_sent_mfa_choice
        && !profile.preferred_mfa_choice.trim().is_empty()
    {
        let pref = profile.preferred_mfa_choice.trim();
        if let Some(ch) = prompt
            .event
            .choices
            .iter()
            .find(|c| c.value == pref || c.label.eq_ignore_ascii_case(pref))
        {
            *auto_sent_mfa_choice = true;
            let mut guard = active_ref.lock().unwrap();
            if let Some(active) = guard.as_mut() {
                let _ = active
                    .writer
                    .write_all(format!("{}\r\n", ch.value).as_bytes());
                let _ = active.writer.flush();
                drop(guard);
                detector.clear_pending_after_input();

                VpnEngine::emit_log(
                    app,
                    "info",
                    format!("Автовыбор MFA: {} (сохранено в профиле). Ожидание ответа сервера...", ch.label),
                );

                update_snap_direct(app, snapshot_ref, |s| {
                    s.status = ConnectionStatus::Connecting;
                    s.status_detail = Some("Ожидание ответа сервера...".to_string());
                    s.awaiting_confirmation = false;
                });
                return;
            }
        }
    }

    // 2. Try automatic submission from saved profile / Credential Manager (once per attempt)
    let auto_value: Option<(&str, &str)> = match prompt.kind {
        PromptKind::Username if !*auto_sent_user && !profile.username.trim().is_empty() => {
            *auto_sent_user = true;
            Some((profile.username.trim(), "Автоподстановка имени пользователя"))
        }
        PromptKind::VpnPassword if !*auto_sent_vpn_pass && !vpn_password.is_empty() => {
            *auto_sent_vpn_pass = true;
            Some((vpn_password, "Автоподстановка пароля из Windows Credential Manager"))
        }
        PromptKind::KeyPassword if !*auto_sent_key_pass && !key_password.is_empty() => {
            *auto_sent_key_pass = true;
            Some((key_password, "Автоподстановка пароля ключа из Windows Credential Manager"))
        }
        _ => None,
    };

    if let Some((val, log_msg)) = auto_value {
        let mut guard = active_ref.lock().unwrap();
        if let Some(active) = guard.as_mut() {
            let _ = active.writer.write_all(format!("{}\r\n", val).as_bytes());
            let _ = active.writer.flush();
            detector.clear_pending_after_input();
            drop(guard);
            if snapshot_ref.lock().unwrap().awaiting_confirmation {
                update_snap_direct(app, snapshot_ref, |s| {
                    s.awaiting_confirmation = false;
                    if s.status == ConnectionStatus::Connecting {
                        s.status_detail = None;
                    }
                });
            }
            VpnEngine::emit_log(app, "info", log_msg);
            return;
        }
    }

    // 3. Otherwise store authoritative pending MFA prompt and open/focus GUI
    *pending_prompt_ref.lock().unwrap() = Some(prompt.event.clone());

    detector.clear_pending_after_input();

    update_snap_direct(app, snapshot_ref, |s| {
        s.status = ConnectionStatus::WaitingMfa;
        s.status_detail = None;
        s.awaiting_confirmation = false;
    });

    VpnEngine::emit_log(
        app,
        "warn",
        format!("Ожидание интерактивного ввода: {}", prompt.event.prompt_label),
    );
    let _ = app.emit("mfa-prompt", &prompt.event);

    // Bring window to front (or recreate if unloaded in tray) so the user never misses an MFA challenge
    if let Some(wm) = app.try_state::<WindowManager>() {
        wm.show_for_auth(app, attempt_id);
    }
}

fn update_snap_direct(
    app: &AppHandle,
    snapshot_ref: &Arc<Mutex<ConnectionSnapshot>>,
    mutator: impl FnOnce(&mut ConnectionSnapshot),
) {
    let snap = {
        let mut guard = snapshot_ref.lock().unwrap();
        mutator(&mut guard);
        guard.clone()
    };
    let _ = app.emit("vpn-status", &snap);
    tray::update_tray_status(
        app,
        snap.status,
        snap.profile_id.as_deref(),
        snap.awaiting_confirmation,
    );
}

fn decode_console_bytes(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => {
            let (cow, _, _) = encoding_rs::WINDOWS_1251.decode(bytes);
            cow.into_owned()
        }
    }
}

fn classify_log_level(line: &str) -> &'static str {
    let lower = line.to_ascii_lowercase();
    if lower.contains("error")
        || lower.contains("failed")
        || lower.contains("ошибка")
        || lower.contains("cannot ")
        || lower.contains("ssl connection failure")
    {
        "error"
    } else if lower.contains("warn")
        || lower.contains("предупреждение")
        || lower.contains("отклонена")
    {
        "warn"
    } else if is_tunnel_connected_line(line) || lower.contains("применено") {
        "success"
    } else {
        "info"
    }
}

fn split_shell_args(raw: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut quote_char = '"';

    for ch in raw.chars() {
        if in_quotes {
            if ch == quote_char {
                in_quotes = false;
            } else {
                current.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            in_quotes = true;
            quote_char = ch;
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                args.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

fn build_command_preview(oc_path: &Path, args: &[String]) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(quote_if_needed(&oc_path.to_string_lossy()));
    for a in args {
        parts.push(quote_if_needed(a));
    }
    parts.join(" ")
}

fn quote_if_needed(s: &str) -> String {
    if s.contains(' ') {
        format!("\"{}\"", s)
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_buffer_preserves_monotonic_seq_after_clear_and_caps_size() {
        let mut buf = LogBuffer::new();
        let (initial_seq, initial_logs) = buf.snapshot();
        assert_eq!(initial_seq, 3);
        assert_eq!(initial_logs.len(), 3);

        let cleared_seq = buf.clear();
        assert_eq!(cleared_seq, 3);
        let (seq_after_clear, logs_after_clear) = buf.snapshot();
        assert_eq!(seq_after_clear, 3);
        assert!(logs_after_clear.is_empty());

        let next = buf.push("12:00:00", "info", "after clear".to_string());
        assert_eq!(next.seq, 4);

        for i in 0..700 {
            buf.push("12:00:01", "info", format!("line {}", i));
        }
        let (final_seq, final_logs) = buf.snapshot();
        assert_eq!(final_seq, 704);
        assert_eq!(final_logs.len(), MAX_LOG_RING);
        assert_eq!(final_logs.first().unwrap().seq, 105);
        assert_eq!(final_logs.last().unwrap().seq, 704);
    }

    #[test]
    fn mfa_submission_validates_prompt_id_strictly() {
        let sample = MfaPromptEvent {
            prompt_id: "prompt-123".to_string(),
            prompt_label: "Response:".to_string(),
            context_lines: vec![],
            choices: vec![],
            is_secret: false,
            allow_empty_enter: true,
        };

        assert!(validate_mfa_submission(Some(&sample), "").is_err());
        assert!(validate_mfa_submission(Some(&sample), "   ").is_err());
        assert!(validate_mfa_submission(None, "prompt-123").is_err());
        assert!(validate_mfa_submission(Some(&sample), "other-id").is_err());
        assert_eq!(
            validate_mfa_submission(Some(&sample), "prompt-123")
                .unwrap()
                .prompt_id,
            "prompt-123"
        );
    }
}
