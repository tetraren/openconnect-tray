use crate::engine::VpnEngine;
use crate::models::OpenConnectCheckResult;
use crate::storage;
use anyhow::{anyhow, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use tauri::{AppHandle, Emitter};
use zip::ZipArchive;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

const OFFICIAL_ARTIFACT_URL: &str =
    "https://gitlab.com/openconnect/openconnect/-/jobs/artifacts/master/download?job=MinGW64/GnuTLS";
const GITLAB_PIPELINES_API: &str =
    "https://gitlab.com/api/v4/projects/openconnect%2Fopenconnect/pipelines?ref=master&status=success&per_page=5";
const OFFICIAL_VPNC_SCRIPT_WIN_URL: &str =
    "https://gitlab.com/openconnect/vpnc-scripts/-/raw/master/vpnc-script-win.js";
const CLI_META_FILENAME: &str = ".cli-meta.json";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliDownloadProgress {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliMeta {
    pub commit_sha: Option<String>,
    pub short_sha: Option<String>,
    pub job_id: Option<u64>,
    pub version_line: Option<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone)]
pub struct ResolvedCliArtifact {
    pub job_id: u64,
    pub commit_sha: String,
    pub short_sha: String,
    pub date: Option<String>,
    pub artifact_url: String,
}

#[derive(Deserialize)]
struct GitLabPipeline {
    id: u64,
    #[serde(default)]
    sha: String,
    #[serde(default)]
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct GitLabJobCommit {
    #[serde(default)]
    id: String,
    #[serde(default)]
    short_id: String,
    #[serde(default)]
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct GitLabJob {
    id: u64,
    name: String,
    status: String,
    #[serde(default)]
    finished_at: Option<String>,
    #[serde(default)]
    commit: Option<GitLabJobCommit>,
}

struct TempDirGuard {
    path: PathBuf,
    armed: bool,
}

impl TempDirGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if self.armed && self.path.exists() {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn emit_progress(
    app: &AppHandle,
    stage: &str,
    downloaded: u64,
    total: Option<u64>,
    message: impl Into<String>,
) {
    let percent = total.and_then(|t| {
        if t > 0 {
            Some(((downloaded.saturating_mul(100)) / t).min(100) as u8)
        } else {
            None
        }
    });
    let _ = app.emit(
        "cli-download-progress",
        CliDownloadProgress {
            stage: stage.to_string(),
            downloaded_bytes: downloaded,
            total_bytes: total,
            percent,
            message: message.into(),
        },
    );
}

pub fn read_cli_meta(cli_dir: &Path) -> Option<CliMeta> {
    let path = cli_dir.join(CLI_META_FILENAME);
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn write_cli_meta(dir: &Path, meta: &CliMeta) {
    if let Ok(json) = serde_json::to_string_pretty(meta) {
        let _ = fs::write(dir.join(CLI_META_FILENAME), json);
    }
}

/// Extracts the git commit hash from OpenConnect's `--version` line, e.g.:
/// `OpenConnect version v9.12-302-g8b5e3c1a` -> `Some("8b5e3c1a")`.
pub fn extract_git_sha_from_version_line(line: &str) -> Option<String> {
    static SHA_RE: OnceLock<Regex> = OnceLock::new();
    let re = SHA_RE.get_or_init(|| Regex::new(r"-g([0-9a-fA-F]{7,40})\b").unwrap());
    re.captures(line)
        .map(|c| c[1].to_ascii_lowercase())
}

/// Extracts short display version from `OpenConnect version v9.12-302-g8b5e3c1a` -> `v9.12-302-g8b5e3c1a`.
pub fn extract_short_version_label(line: &str) -> String {
    let trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix("OpenConnect version ") {
        rest.trim().to_string()
    } else {
        trimmed.to_string()
    }
}

/// Returns true if `installed_sha` does NOT match `latest_sha` (prefix-aware).
pub fn is_cli_sha_newer(installed_sha: Option<&str>, latest_sha: &str) -> bool {
    let latest = latest_sha.trim().to_ascii_lowercase();
    if latest.is_empty() {
        return false;
    }
    let Some(cur_raw) = installed_sha else {
        // Installed binary has no git SHA (e.g. older tagged build v9.12) while upstream master has a newer build
        return true;
    };
    let cur = cur_raw.trim().to_ascii_lowercase();
    if cur.is_empty() {
        return true;
    }
    !(latest == cur || latest.starts_with(&cur) || cur.starts_with(&latest))
}

/// Queries GitLab CI for the latest successful `MinGW64/GnuTLS` build on `openconnect/openconnect` master.
pub async fn fetch_latest_cli_artifact(client: &reqwest::Client) -> Result<ResolvedCliArtifact> {
    let resp = client
        .get(GITLAB_PIPELINES_API)
        .send()
        .await
        .context("запрос к GitLab API")?;
    if !resp.status().is_success() {
        return Err(anyhow!("GitLab API вернул статус HTTP {}", resp.status().as_u16()));
    }
    let body = resp.text().await.context("чтение ответа GitLab API")?;
    let pipelines: Vec<GitLabPipeline> =
        serde_json::from_str(&body).context("разбор ответа GitLab API")?;

    for p in pipelines {
        let jobs_url = format!(
            "https://gitlab.com/api/v4/projects/openconnect%2Fopenconnect/pipelines/{}/jobs?per_page=100",
            p.id
        );
        if let Ok(jresp) = client.get(&jobs_url).send().await {
            if jresp.status().is_success() {
                if let Ok(jtext) = jresp.text().await {
                    if let Ok(jobs) = serde_json::from_str::<Vec<GitLabJob>>(&jtext) {
                        if let Some(job) = jobs
                            .iter()
                            .find(|j| j.name == "MinGW64/GnuTLS" && j.status == "success")
                        {
                            let commit_sha = job
                                .commit
                                .as_ref()
                                .map(|c| c.id.as_str())
                                .filter(|s| !s.is_empty())
                                .unwrap_or(p.sha.as_str())
                                .to_ascii_lowercase();
                            if commit_sha.is_empty() {
                                continue;
                            }
                            let short_sha = job
                                .commit
                                .as_ref()
                                .map(|c| c.short_id.as_str())
                                .filter(|s| !s.is_empty())
                                .map(|s| s.to_ascii_lowercase())
                                .unwrap_or_else(|| commit_sha.chars().take(8).collect());
                            let date = job
                                .finished_at
                                .as_deref()
                                .or_else(|| {
                                    job.commit
                                        .as_ref()
                                        .and_then(|c| c.created_at.as_deref())
                                })
                                .or(p.updated_at.as_deref())
                                .and_then(|iso| iso.get(0..10))
                                .map(|d| d.to_string());

                            return Ok(ResolvedCliArtifact {
                                job_id: job.id,
                                commit_sha,
                                short_sha,
                                date,
                                artifact_url: format!(
                                    "https://gitlab.com/api/v4/projects/openconnect%2Fopenconnect/jobs/{}/artifacts",
                                    job.id
                                ),
                            });
                        }
                    }
                }
            }
        }
    }

    Err(anyhow!(
        "Не удалось найти успешную сборку MinGW64/GnuTLS в GitLab API"
    ))
}

async fn download_bytes_with_progress(
    app: &AppHandle,
    client: &reqwest::Client,
    url: &str,
) -> Result<Vec<u8>> {
    let mut resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("ошибка подключения к {}", url))?;

    if !resp.status().is_success() {
        return Err(anyhow!("HTTP {} при скачивании {}", resp.status(), url));
    }

    let total = resp.content_length();
    let mut buf = Vec::with_capacity(total.unwrap_or(8 * 1024 * 1024) as usize);
    let mut downloaded: u64 = 0;
    let mut last_emit_bytes: u64 = 0;

    emit_progress(
        app,
        "downloading",
        0,
        total,
        "Скачивание OpenConnect CLI (MinGW64/GnuTLS)...",
    );

    while let Some(chunk) = resp.chunk().await.context("ошибка чтения потока загрузки")? {
        buf.extend_from_slice(&chunk);
        downloaded += chunk.len() as u64;
        if downloaded - last_emit_bytes >= 128 * 1024 || total.is_some_and(|t| downloaded >= t) {
            last_emit_bytes = downloaded;
            let mb = downloaded as f64 / (1024.0 * 1024.0);
            let msg = match total {
                Some(t) => format!(
                    "Скачивание: {:.1} / {:.1} МБ",
                    mb,
                    t as f64 / (1024.0 * 1024.0)
                ),
                None => format!("Скачивание: {:.1} МБ", mb),
            };
            emit_progress(app, "downloading", downloaded, total, msg);
        }
    }

    Ok(buf)
}

/// Downloads official OpenConnect Windows x64 CLI (MinGW64/GnuTLS + Wintun) into a staging folder,
/// verifies `openconnect.exe --version`, and only on success replaces `<root>/cli/`.
pub async fn download_and_install_cli(
    app: &AppHandle,
    root: &Path,
    engine: &VpnEngine,
) -> Result<OpenConnectCheckResult> {
    install_or_update_cli_staged(app, root, engine, false, None).await
}

/// Safely updates `<root>/cli/`: disconnects any active VPN session, downloads & unpacks into
/// a temporary staging folder, verifies `openconnect.exe`, and only if successful replaces `cli\`.
pub async fn update_installed_cli(
    app: &AppHandle,
    root: &Path,
    engine: &VpnEngine,
    preferred_artifact: Option<ResolvedCliArtifact>,
) -> Result<OpenConnectCheckResult> {
    install_or_update_cli_staged(app, root, engine, true, preferred_artifact).await
}

async fn install_or_update_cli_staged(
    app: &AppHandle,
    root: &Path,
    engine: &VpnEngine,
    disconnect_first: bool,
    preferred_artifact: Option<ResolvedCliArtifact>,
) -> Result<OpenConnectCheckResult> {
    let cli_dir = storage::cli_dir(root);
    fs::create_dir_all(&cli_dir)?;

    if disconnect_first {
        emit_progress(
            app,
            "disconnecting",
            0,
            None,
            "Отключение активного VPN перед обновлением CLI...",
        );
        let app_clone = app.clone();
        let root_clone = root.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let eng = tauri::Manager::state::<VpnEngine>(&app_clone);
            eng.disconnect(&app_clone, &root_clone)
        })
        .await
        .map_err(|e| anyhow!("disconnect task failed: {}", e))??;
    }

    let client = reqwest::Client::builder()
        .user_agent(format!("openconnect-tray/{}", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(180))
        .build()?;

    VpnEngine::emit_log(
        app,
        "info",
        if disconnect_first {
            "Обновление OpenConnect CLI (openconnect/openconnect MinGW64/GnuTLS)..."
        } else {
            "Загрузка официального OpenConnect CLI (openconnect/openconnect MinGW64/GnuTLS)..."
        },
    );

    // Resolve upstream artifact metadata when not provided so we record exact commit SHA
    let mut resolved = preferred_artifact;
    if resolved.is_none() {
        emit_progress(
            app,
            "resolving",
            0,
            None,
            "Поиск последней сборки OpenConnect CLI...",
        );
        if let Ok(art) = fetch_latest_cli_artifact(&client).await {
            resolved = Some(art);
        }
    }

    let zip_bytes = if let Some(ref art) = resolved {
        match download_bytes_with_progress(app, &client, &art.artifact_url).await {
            Ok(b) => b,
            Err(_) => download_bytes_with_progress(app, &client, OFFICIAL_ARTIFACT_URL).await?,
        }
    } else {
        download_bytes_with_progress(app, &client, OFFICIAL_ARTIFACT_URL).await?
    };

    // Unpack strictly into a staging folder next to cli\ so existing cli\ is untouched if extraction fails
    let stage_id: String = uuid::Uuid::new_v4().to_string().chars().take(8).collect();
    let staging_dir = root.join(format!("cli.staging-{}", stage_id));
    fs::create_dir_all(&staging_dir)?;
    let mut staging_guard = TempDirGuard::new(staging_dir.clone());

    emit_progress(
        app,
        "extracting",
        90,
        Some(100),
        "Распаковка OpenConnect CLI во временную папку...",
    );

    let staging_clone = staging_dir.clone();
    tokio::task::spawn_blocking(move || extract_archive_into_cli(&zip_bytes, &staging_clone))
        .await
        .map_err(|e| anyhow!("extract task failed: {}", e))??;

    // Fetch fresh vpnc-script-win.js into staging (fallback to existing cli/vpnc-script-win.js)
    emit_progress(
        app,
        "extracting",
        94,
        Some(100),
        "Обновление vpnc-script-win.js...",
    );
    let stage_vpnc = staging_dir.join("vpnc-script-win.js");
    let mut got_vpnc = false;
    if let Ok(resp) = client.get(OFFICIAL_VPNC_SCRIPT_WIN_URL).send().await {
        if resp.status().is_success() {
            if let Ok(script_bytes) = resp.bytes().await {
                if fs::write(&stage_vpnc, &script_bytes).is_ok() {
                    got_vpnc = true;
                }
            }
        }
    }
    if !got_vpnc {
        let existing_vpnc = cli_dir.join("vpnc-script-win.js");
        if existing_vpnc.exists() {
            let _ = fs::copy(&existing_vpnc, &stage_vpnc);
        }
    }

    // Preserve README.txt if present in existing cli/
    let existing_readme = cli_dir.join("README.txt");
    if existing_readme.exists() && !staging_dir.join("README.txt").exists() {
        let _ = fs::copy(&existing_readme, staging_dir.join("README.txt"));
    }

    // Verify staged openconnect.exe BEFORE touching the live cli\ directory!
    emit_progress(
        app,
        "verifying",
        97,
        Some(100),
        "Проверка распакованного openconnect.exe...",
    );
    let staged_exe = staging_dir.join("openconnect.exe");
    let staged_check = engine.check_openconnect(root, Some(&staged_exe.to_string_lossy()));
    if !staged_check.exists || staged_check.error.is_some() {
        return Err(anyhow!(
            "Проверка новой версии openconnect.exe не пройдена (текущая папка cli\\ не изменена): {:?}",
            staged_check.error
        ));
    }

    // Persist metadata into staging before swap
    let version_line = staged_check.version_line.clone();
    let inferred_sha = version_line
        .as_deref()
        .and_then(extract_git_sha_from_version_line);
    let commit_sha = resolved
        .as_ref()
        .map(|r| r.commit_sha.clone())
        .or_else(|| inferred_sha.clone());
    let short_sha = resolved
        .as_ref()
        .map(|r| r.short_sha.clone())
        .or_else(|| {
            commit_sha
                .as_deref()
                .map(|s| s.chars().take(8).collect::<String>())
        });
    write_cli_meta(
        &staging_dir,
        &CliMeta {
            commit_sha,
            short_sha,
            job_id: resolved.as_ref().map(|r| r.job_id),
            version_line: version_line.clone(),
            updated_at_ms: chrono::Utc::now().timestamp_millis(),
        },
    );

    // Swap verified staging folder into cli\
    emit_progress(
        app,
        "installing",
        99,
        Some(100),
        "Замена файлов в папке cli\\...",
    );
    let swapped_atomically = replace_cli_dir_from_staging(&staging_dir, &cli_dir, &stage_id)?;
    if swapped_atomically {
        staging_guard.disarm();
    } else {
        // Fallback copy succeeded; let guard clean up staging_dir
        drop(staging_guard);
    }

    // Reset openconnect_path to default (./cli/openconnect.exe) if it previously pointed to a missing file
    // or during an explicit CLI update so the updated managed CLI is used.
    if let Ok(mut cfg) = storage::load_config(root) {
        let resolved_path = storage::resolve_openconnect_path(root, &cfg);
        let mut changed = false;
        if !resolved_path.exists() {
            cfg.openconnect_path = String::new();
            changed = true;
        }
        if cfg.skipped_cli_version.is_some() {
            cfg.skipped_cli_version = None;
            changed = true;
        }
        if changed {
            let _ = storage::save_config(root, &cfg);
        }
    }

    let cli_exe = cli_dir.join("openconnect.exe");
    let final_check = engine.check_openconnect(root, Some(&cli_exe.to_string_lossy()));
    if !final_check.exists || final_check.error.is_some() {
        return Err(anyhow!(
            "После замены openconnect.exe не прошёл проверку: {:?}",
            final_check.error
        ));
    }

    let ver = final_check
        .version_line
        .clone()
        .unwrap_or_else(|| "OpenConnect CLI".to_string());
    emit_progress(
        app,
        "done",
        100,
        Some(100),
        format!("Установлено: {}", ver),
    );
    VpnEngine::emit_log(
        app,
        "success",
        format!(
            "OpenConnect CLI {} в {} ({})",
            if disconnect_first { "обновлён" } else { "установлен" },
            cli_exe.display(),
            ver
        ),
    );

    Ok(final_check)
}

/// Replaces `cli_dir` with verified `staging_dir`.
/// Attempts an atomic directory swap with automatic rollback first; if `cli_dir` cannot be renamed
/// (e.g., an external folder handle is open), falls back to copying files over `cli_dir`.
/// Returns `Ok(true)` if `staging_dir` was moved directly into `cli_dir`, `Ok(false)` if copied.
fn replace_cli_dir_from_staging(
    staging_dir: &Path,
    cli_dir: &Path,
    id: &str,
) -> Result<bool> {
    let parent = cli_dir
        .parent()
        .ok_or_else(|| anyhow!("invalid cli_dir path"))?;
    let backup_dir = parent.join(format!("cli.backup-{}", id));

    if !cli_dir.exists() {
        fs::rename(staging_dir, cli_dir).context("перенос новой папки cli\\")?;
        return Ok(true);
    }

    if fs::rename(cli_dir, &backup_dir).is_ok() {
        match fs::rename(staging_dir, cli_dir) {
            Ok(()) => {
                let _ = fs::remove_dir_all(&backup_dir);
                return Ok(true);
            }
            Err(e) => {
                // Roll back backup immediately so cli\ is never left missing
                let _ = fs::rename(&backup_dir, cli_dir);
                return Err(anyhow!("не удалось заменить папку cli\\: {}", e));
            }
        }
    }

    // Fallback: overwrite files in-place from verified staging directory
    copy_dir_recursive(staging_dir, cli_dir)
        .context("копирование обновлённых файлов в папку cli\\")?;
    Ok(false)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else {
            fs::copy(&src_path, &dst_path).with_context(|| {
                format!("копирование {} -> {}", src_path.display(), dst_path.display())
            })?;
        }
    }
    Ok(())
}

fn extract_archive_into_cli(zip_bytes: &[u8], cli_dir: &Path) -> Result<()> {
    let reader = Cursor::new(zip_bytes);
    let mut archive = ZipArchive::new(reader).context("архив повреждён или не является ZIP")?;

    // Check whether the zip directly contains openconnect.exe or contains the official NSIS installer
    let mut direct_oc_prefix: Option<String> = None;
    let mut installer_entry_name: Option<String> = None;

    for i in 0..archive.len() {
        let file = archive.by_index(i)?;
        let name = file.name().replace('\\', "/");
        let lower = name.to_ascii_lowercase();
        if lower.ends_with("/openconnect.exe") || lower == "openconnect.exe" {
            let prefix = name
                .rsplit_once('/')
                .map(|(p, _)| format!("{}/", p))
                .unwrap_or_default();
            direct_oc_prefix = Some(prefix);
            break;
        }
        if lower.ends_with(".exe") && lower.contains("openconnect-installer") {
            // Prefer shortest canonical name (e.g. openconnect-installer-MinGW64-GnuTLS.exe)
            if installer_entry_name
                .as_ref()
                .is_none_or(|prev| name.len() < prev.len())
            {
                installer_entry_name = Some(name);
            }
        }
    }

    if let Some(prefix) = direct_oc_prefix {
        // Direct portable ZIP layout: unpack files under prefix straight into cli_dir
        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?;
            let name = file.name().replace('\\', "/");
            if !name.starts_with(&prefix) || file.is_dir() {
                continue;
            }
            let rel = &name[prefix.len()..];
            if rel.is_empty() || rel.contains("..") {
                continue;
            }
            let out_path = cli_dir.join(rel);
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&out_path)?;
            std::io::copy(&mut file, &mut out)?;
        }
        return Ok(());
    }

    if let Some(inst_name) = installer_entry_name {
        // Official upstream GitLab CI NSIS package
        let temp_inst: PathBuf = std::env::temp_dir().join(format!(
            "openconnect-installer-{}.exe",
            uuid::Uuid::new_v4().to_string().chars().take(8).collect::<String>()
        ));

        {
            let mut entry = archive.by_name(&inst_name)?;
            let mut out = File::create(&temp_inst)?;
            std::io::copy(&mut entry, &mut out)?;
            out.flush()?;
        }

        // Strategy 1 (preferred): extract NSIS archive directly via 7-Zip (100% portable, no registry/shortcuts)
        let extracted_via_7z = try_extract_with_7zip(&temp_inst, cli_dir);

        // Strategy 2 (fallback): run NSIS silent installer and copy from fallback Program Files if .onInit overrode /D=
        let install_res = if extracted_via_7z && cli_dir.join("openconnect.exe").exists() {
            Ok(())
        } else {
            run_nsis_silent_extract(&temp_inst, cli_dir)
        };

        let _ = fs::remove_file(&temp_inst);
        install_res?;

        // Clean up NSIS artifacts from portable cli/ folder if created
        for junk in ["Uninstall.exe", "uninstall.exe"] {
            let p = cli_dir.join(junk);
            if p.exists() {
                let _ = fs::remove_file(&p);
            }
        }
        let plugins_dir = cli_dir.join("$PLUGINSDIR");
        if plugins_dir.exists() {
            let _ = fs::remove_dir_all(&plugins_dir);
        }

        if !cli_dir.join("openconnect.exe").exists() {
            return Err(anyhow!(
                "Не удалось извлечь openconnect.exe в {} (попробуйте установить 7-Zip или указать openconnect.exe вручную)",
                cli_dir.display()
            ));
        }
        return Ok(());
    }

    Err(anyhow!(
        "В скачанном архиве не найден ни openconnect.exe, ни установщик OpenConnect"
    ))
}

fn find_7z_binary() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from("7z.exe"),
        PathBuf::from(r"C:\Program Files\7-Zip\7z.exe"),
        PathBuf::from(r"C:\Program Files (x86)\7-Zip\7z.exe"),
    ];
    for c in candidates {
        if c.is_absolute() {
            if c.exists() {
                return Some(c);
            }
        } else {
            let mut probe = Command::new(&c);
            probe.arg("--help");
            #[cfg(windows)]
            probe.creation_flags(CREATE_NO_WINDOW);
            if probe.output().is_ok() {
                return Some(c);
            }
        }
    }
    None
}

fn try_extract_with_7zip(installer_exe: &Path, target_dir: &Path) -> bool {
    let Some(seven_z) = find_7z_binary() else {
        return false;
    };
    let mut cmd = Command::new(seven_z);
    cmd.arg("x")
        .arg("-y")
        .arg(format!("-o{}", target_dir.display()))
        .arg("-xr!$PLUGINSDIR")
        .arg("-xr!Uninstall.exe")
        .arg(installer_exe);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    matches!(cmd.status(), Ok(s) if s.success())
}

fn run_nsis_silent_extract(installer_exe: &Path, target_dir: &Path) -> Result<()> {
    let mut cmd = Command::new(installer_exe);
    cmd.arg("/S");
    // NSIS requires `/D=<path>` to be the LAST argument WITHOUT quotes around `<path>`!
    #[cfg(windows)]
    {
        cmd.raw_arg(format!("/D={}", target_dir.display()));
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        cmd.arg(format!("/D={}", target_dir.display()));
    }

    let status = cmd
        .status()
        .with_context(|| format!("запуск {}", installer_exe.display()))?;
    if !status.success() {
        return Err(anyhow!(
            "Установщик OpenConnect завершился с кодом {:?}",
            status.code()
        ));
    }

    // Upstream openconnect.nsi `.onInit` can override `/D=` with Program Files\OpenConnect;
    // if so, copy the installed binaries into our portable `cli/` folder.
    if !target_dir.join("openconnect.exe").exists() {
        let fallback_dirs = [
            PathBuf::from(r"C:\Program Files\OpenConnect"),
            PathBuf::from(r"C:\Program Files (x86)\OpenConnect"),
        ];
        for src_dir in fallback_dirs {
            if src_dir.join("openconnect.exe").exists() {
                if let Ok(entries) = fs::read_dir(&src_dir) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if !p.is_file() {
                            continue;
                        }
                        let name = entry.file_name().to_string_lossy().to_string();
                        if name.eq_ignore_ascii_case("uninstall.exe") {
                            continue;
                        }
                        let _ = fs::copy(&p, target_dir.join(&name));
                    }
                }
                if target_dir.join("openconnect.exe").exists() {
                    break;
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_git_sha_and_compares_cli_builds() {
        assert_eq!(
            extract_git_sha_from_version_line("OpenConnect version v9.12-302-g8b5e3c1a").as_deref(),
            Some("8b5e3c1a")
        );
        assert_eq!(
            extract_git_sha_from_version_line("OpenConnect version v9.12-302-g8B5E3C1A-dirty")
                .as_deref(),
            Some("8b5e3c1a")
        );
        assert_eq!(
            extract_git_sha_from_version_line("OpenConnect version v9.12"),
            None
        );

        let full = "8b5e3c1a99990000111122223333444455556666";
        assert!(!is_cli_sha_newer(Some("8b5e3c1a"), full));
        assert!(!is_cli_sha_newer(Some(full), full));
        assert!(is_cli_sha_newer(Some("deadbeef"), full));
        assert!(is_cli_sha_newer(None, full));
    }
}
