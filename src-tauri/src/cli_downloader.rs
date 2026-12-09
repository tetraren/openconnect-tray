use crate::engine::VpnEngine;
use crate::models::OpenConnectCheckResult;
use crate::storage;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use tauri::{AppHandle, Emitter};
use zip::ZipArchive;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

const OFFICIAL_ARTIFACT_URL: &str =
    "https://gitlab.com/openconnect/openconnect/-/jobs/artifacts/master/download?job=MinGW64/GnuTLS";
const GITLAB_PIPELINES_API: &str =
    "https://gitlab.com/api/v4/projects/openconnect%2Fopenconnect/pipelines?ref=master&status=success&per_page=3";
const OFFICIAL_VPNC_SCRIPT_WIN_URL: &str =
    "https://gitlab.com/openconnect/vpnc-scripts/-/raw/master/vpnc-script-win.js";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliDownloadProgress {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
    pub message: String,
}

#[derive(Deserialize)]
struct GitLabPipeline {
    id: u64,
}

#[derive(Deserialize)]
struct GitLabJob {
    id: u64,
    name: String,
    status: String,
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

async fn resolve_fallback_artifact_url(client: &reqwest::Client) -> Result<String> {
    let resp = client
        .get(GITLAB_PIPELINES_API)
        .send()
        .await
        .context("запрос к GitLab API")?;
    if !resp.status().is_success() {
        return Err(anyhow!("GitLab API вернул статус {}", resp.status()));
    }
    let body = resp.text().await?;
    let pipelines: Vec<GitLabPipeline> = serde_json::from_str(&body)?;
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
                            return Ok(format!(
                                "https://gitlab.com/api/v4/projects/openconnect%2Fopenconnect/jobs/{}/artifacts",
                                job.id
                            ));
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

/// Downloads official OpenConnect Windows x64 CLI (MinGW64/GnuTLS + Wintun) and unpacks it into `<root>/cli/`.
pub async fn download_and_install_cli(
    app: &AppHandle,
    root: &Path,
    engine: &VpnEngine,
) -> Result<OpenConnectCheckResult> {
    let cli_dir = storage::cli_dir(root);
    fs::create_dir_all(&cli_dir)?;

    let client = reqwest::Client::builder()
        .user_agent("openconnect-tray/0.9")
        .timeout(std::time::Duration::from_secs(180))
        .build()?;

    VpnEngine::emit_log(
        app,
        "info",
        "Загрузка официального OpenConnect CLI (openconnect/openconnect MinGW64/GnuTLS)...",
    );

    // Try direct permanent artifact URL first; fall back to GitLab API latest successful pipeline
    let zip_bytes = match download_bytes_with_progress(app, &client, OFFICIAL_ARTIFACT_URL).await {
        Ok(b) => b,
        Err(first_err) => {
            emit_progress(
                app,
                "resolving",
                0,
                None,
                "Поиск последнего успешного артефакта OpenConnect...",
            );
            let fallback_url = resolve_fallback_artifact_url(&client)
                .await
                .map_err(|e| anyhow!("{}; fallback: {}", first_err, e))?;
            download_bytes_with_progress(app, &client, &fallback_url).await?
        }
    };

    emit_progress(
        app,
        "extracting",
        100,
        Some(100),
        "Распаковка OpenConnect CLI в папку cli\\...",
    );

    let cli_dir_clone = cli_dir.clone();
    tokio::task::spawn_blocking(move || extract_archive_into_cli(&zip_bytes, &cli_dir_clone))
        .await
        .map_err(|e| anyhow!("extract task failed: {}", e))??;

    // Also fetch official vpnc-script-win.js into cli/ so Server routing mode works out of the box
    let vpnc_win_path = cli_dir.join("vpnc-script-win.js");
    if !vpnc_win_path.exists() {
        emit_progress(
            app,
            "extracting",
            95,
            Some(100),
            "Загрузка официального vpnc-script-win.js...",
        );
        if let Ok(resp) = client.get(OFFICIAL_VPNC_SCRIPT_WIN_URL).send().await {
            if resp.status().is_success() {
                if let Ok(script_bytes) = resp.bytes().await {
                    let _ = fs::write(&vpnc_win_path, &script_bytes);
                }
            }
        }
    }

    // Reset openconnect_path to default (./cli/openconnect.exe) if it previously pointed to a missing file
    if let Ok(mut cfg) = storage::load_config(root) {
        let resolved = storage::resolve_openconnect_path(root, &cfg);
        if !resolved.exists() {
            cfg.openconnect_path = String::new();
            let _ = storage::save_config(root, &cfg);
        }
    }

    let cli_exe = cli_dir.join("openconnect.exe");
    let check = engine.check_openconnect(root, Some(&cli_exe.to_string_lossy()));
    if !check.exists || check.error.is_some() {
        return Err(anyhow!(
            "Распаковка завершилась, но openconnect.exe не прошёл проверку: {:?}",
            check.error
        ));
    }

    let ver = check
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
        format!("OpenConnect CLI установлен в {} ({})", cli_exe.display(), ver),
    );

    Ok(check)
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
