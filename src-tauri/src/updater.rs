use crate::cli_downloader::{
    self, extract_git_sha_from_version_line, extract_short_version_label, is_cli_sha_newer,
    ResolvedCliArtifact,
};
use crate::engine::VpnEngine;
use crate::models::{AppUpdateInfo, CliUpdateInfo, UpdateCheckResult};
use crate::storage;
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use url::Url;

pub const REPO_RELEASES_URL: &str = "https://github.com/tetraren/openconnect-tray/releases";
const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/tetraren/openconnect-tray/releases/latest";

#[derive(Deserialize)]
struct GithubLatestRelease {
    tag_name: String,
    html_url: Option<String>,
    name: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

struct UpdateStateInner {
    cached: Option<UpdateCheckResult>,
    latest_cli_artifact: Option<ResolvedCliArtifact>,
}

pub struct UpdateState {
    inner: Mutex<UpdateStateInner>,
}

impl UpdateState {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(UpdateStateInner {
                cached: None,
                latest_cli_artifact: None,
            }),
        }
    }

    pub fn current_version() -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    pub fn get_cached(&self, root: &Path) -> Option<UpdateCheckResult> {
        let mut res = self.inner.lock().unwrap().cached.clone()?;
        apply_skip_flags_from_config(root, &mut res);
        Some(res)
    }

    pub fn get_latest_cli_artifact(&self) -> Option<ResolvedCliArtifact> {
        self.inner.lock().unwrap().latest_cli_artifact.clone()
    }

    pub fn mark_cli_updated(&self, app: &AppHandle, root: &Path, new_version_line: Option<String>) {
        let updated_res = {
            let mut guard = self.inner.lock().unwrap();
            if let Some(res) = guard.cached.as_mut() {
                res.cli.installed = true;
                res.cli.current_version = new_version_line
                    .as_deref()
                    .map(extract_short_version_label);
                res.cli.update_available = false;
                res.cli.skipped = false;
                res.cli.error = None;
                let mut cloned = res.clone();
                apply_skip_flags_from_config(root, &mut cloned);
                Some(cloned)
            } else {
                None
            }
        };
        if let Some(res) = updated_res {
            let _ = app.emit("update-available", &res);
        }
    }

    pub fn skip_update(&self, app: &AppHandle, root: &Path, target: &str, version_id: &str) -> Result<Option<UpdateCheckResult>> {
        let norm = normalize_version_str(version_id);
        if norm.is_empty() {
            return Ok(self.get_cached(root));
        }
        let mut cfg = storage::load_config(root)?;
        match target {
            "app" => cfg.skipped_app_version = Some(norm),
            "cli" => cfg.skipped_cli_version = Some(norm.to_ascii_lowercase()),
            _ => return Err(anyhow!("Неизвестная цель пропуска обновления: {}", target)),
        }
        storage::save_config(root, &cfg)?;

        let updated = self.get_cached(root);
        if let Some(ref res) = updated {
            let _ = app.emit("update-available", res);
        }
        Ok(updated)
    }

    fn store_result(&self, result: &UpdateCheckResult, artifact: Option<ResolvedCliArtifact>) {
        let mut guard = self.inner.lock().unwrap();
        guard.cached = Some(result.clone());
        if artifact.is_some() {
            guard.latest_cli_artifact = artifact;
        }
    }
}

fn apply_skip_flags_from_config(root: &Path, res: &mut UpdateCheckResult) {
    let cfg = storage::load_config(root).unwrap_or_default();
    res.app.skipped = is_version_skipped(
        res.app.latest_version.as_deref(),
        cfg.skipped_app_version.as_deref(),
    );
    res.cli.skipped = is_version_skipped(
        res.cli.latest_id.as_deref(),
        cfg.skipped_cli_version.as_deref(),
    );
}

pub fn is_version_skipped(latest: Option<&str>, skipped: Option<&str>) -> bool {
    let (Some(l), Some(s)) = (latest, skipped) else {
        return false;
    };
    let ln = normalize_version_str(l).to_ascii_lowercase();
    let sn = normalize_version_str(s).to_ascii_lowercase();
    !ln.is_empty() && !sn.is_empty() && (ln == sn || ln.starts_with(&sn) || sn.starts_with(&ln))
}

/// Checks both `openconnect-tray` (GitHub Releases) and `openconnect-cli` (GitLab CI MinGW64/GnuTLS)
/// in parallel.
/// - When `manual == false` (startup), skipped versions stay marked `skipped: true` so the startup banner
///   does not re-prompt for a version the user previously declined (until a newer version appears).
/// - When `manual == true` (button click), callers always present available updates regardless of `skipped`.
pub async fn check_all_updates(
    app: Option<&AppHandle>,
    root: &Path,
    engine: &VpnEngine,
    state: &UpdateState,
    manual: bool,
) -> UpdateCheckResult {
    let current_app = UpdateState::current_version();
    let now_ms = chrono::Utc::now().timestamp_millis();

    let (app_info, (cli_info, resolved_artifact)) = tokio::join!(
        check_app_update(&current_app),
        check_cli_update(root, engine),
    );

    let mut result = UpdateCheckResult {
        app: app_info,
        cli: cli_info,
        checked_at_ms: now_ms,
    };
    apply_skip_flags_from_config(root, &mut result);

    // Cache result whenever at least one check succeeded, or on manual check
    if result.app.error.is_none() || result.cli.error.is_none() || manual {
        state.store_result(&result, resolved_artifact);
    }

    if let Some(app_handle) = app {
        let should_notify = (result.app.update_available && !result.app.skipped)
            || (result.cli.update_available && !result.cli.skipped);
        if should_notify {
            let _ = app_handle.emit("update-available", &result);
        }
    }

    result
}

async fn check_app_update(current: &str) -> AppUpdateInfo {
    match fetch_latest_github_release(current).await {
        Ok(rel) => {
            let latest_norm = normalize_version_str(&rel.tag_name);
            let update_available =
                !rel.draft && !rel.prerelease && is_newer_version(current, &latest_norm);
            let release_url = rel
                .html_url
                .as_deref()
                .filter(|u| is_allowed_release_url(u))
                .unwrap_or(REPO_RELEASES_URL)
                .to_string();
            AppUpdateInfo {
                current_version: current.to_string(),
                latest_version: Some(latest_norm),
                update_available,
                skipped: false,
                release_url,
                release_name: rel.name.filter(|s| !s.trim().is_empty()),
                error: None,
            }
        }
        Err(e) => AppUpdateInfo {
            current_version: current.to_string(),
            latest_version: None,
            update_available: false,
            skipped: false,
            release_url: REPO_RELEASES_URL.to_string(),
            release_name: None,
            error: Some(e.to_string()),
        },
    }
}

async fn check_cli_update(
    root: &Path,
    engine: &VpnEngine,
) -> (CliUpdateInfo, Option<ResolvedCliArtifact>) {
    let check = engine.check_openconnect(root, None);
    let installed = check.exists && check.error.is_none();
    let current_line = check.version_line.clone();
    let current_label = current_line.as_deref().map(extract_short_version_label);

    // Determine installed commit SHA from cli/.cli-meta.json (if matching current binary) or `--version` output
    let cli_dir = storage::cli_dir(root);
    let installed_sha = if installed {
        let meta_sha = cli_downloader::read_cli_meta(&cli_dir).and_then(|m| {
            let same_binary = match (m.version_line.as_deref(), current_line.as_deref()) {
                (Some(a), Some(b)) => a.trim() == b.trim(),
                _ => false,
            };
            if same_binary {
                m.commit_sha.or(m.short_sha)
            } else {
                None
            }
        });
        meta_sha.or_else(|| {
            current_line
                .as_deref()
                .and_then(extract_git_sha_from_version_line)
        })
    } else {
        None
    };

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(format!("openconnect-tray/{}", env!("CARGO_PKG_VERSION")))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return (
                CliUpdateInfo {
                    installed,
                    current_version: current_label,
                    latest_id: None,
                    latest_label: None,
                    update_available: false,
                    skipped: false,
                    error: Some(e.to_string()),
                },
                None,
            );
        }
    };

    match cli_downloader::fetch_latest_cli_artifact(&client).await {
        Ok(art) => {
            let update_available =
                installed && is_cli_sha_newer(installed_sha.as_deref(), &art.commit_sha);
            let latest_label = match &art.date {
                Some(d) => format!("git-{} ({})", art.short_sha, d),
                None => format!("git-{}", art.short_sha),
            };
            let info = CliUpdateInfo {
                installed,
                current_version: current_label,
                latest_id: Some(art.commit_sha.clone()),
                latest_label: Some(latest_label),
                update_available,
                skipped: false,
                error: None,
            };
            (info, Some(art))
        }
        Err(e) => (
            CliUpdateInfo {
                installed,
                current_version: current_label,
                latest_id: None,
                latest_label: None,
                update_available: false,
                skipped: false,
                error: Some(e.to_string()),
            },
            None,
        ),
    }
}

async fn fetch_latest_github_release(current_version: &str) -> Result<GithubLatestRelease> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent(format!("openconnect-tray/{}", current_version))
        .build()
        .context("не удалось создать HTTP-клиент")?;

    let resp = client
        .get(LATEST_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("не удалось подключиться к GitHub")?;

    let status = resp.status();
    if !status.is_success() {
        return Err(anyhow!("GitHub вернул статус HTTP {}", status.as_u16()));
    }

    let body = resp.text().await.context("ошибка чтения ответа GitHub")?;
    let parsed: GithubLatestRelease =
        serde_json::from_str(&body).context("ошибка разбора JSON ответа GitHub")?;
    Ok(parsed)
}

/// Validates that a URL points strictly to the official repository on GitHub over HTTPS.
pub fn is_allowed_release_url(raw: &str) -> bool {
    let Ok(parsed) = Url::parse(raw.trim()) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.host_str() == Some("github.com")
        && parsed.path().starts_with("/tetraren/openconnect-tray")
}

/// Opens a validated GitHub release URL in the user's default browser.
pub fn open_release_url(raw: &str) -> Result<()> {
    let trimmed = raw.trim();
    if !is_allowed_release_url(trimmed) {
        return Err(anyhow!("Недопустимый URL страницы загрузки"));
    }

    #[cfg(windows)]
    {
        Command::new("explorer.exe")
            .arg(trimmed)
            .spawn()
            .context("не удалось открыть браузер")?;
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = trimmed;
        Err(anyhow!("Открытие ссылок поддерживается только на Windows"))
    }
}

pub fn normalize_version_str(raw: &str) -> String {
    raw.trim()
        .trim_start_matches(['v', 'V'])
        .trim()
        .to_string()
}

fn parse_semver_tuple(raw: &str) -> Option<(u64, u64, u64, bool)> {
    let norm = normalize_version_str(raw);
    if norm.is_empty() {
        return None;
    }
    let (core, is_prerelease) = match norm.split_once('-') {
        Some((c, _)) => (c, true),
        None => (norm.as_str(), false),
    };
    let core = core.split('+').next().unwrap_or(core);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch, is_prerelease))
}

/// Returns `true` if `latest` is strictly newer than `current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let Some((c_maj, c_min, c_pat, c_pre)) = parse_semver_tuple(current) else {
        return false;
    };
    let Some((l_maj, l_min, l_pat, l_pre)) = parse_semver_tuple(latest) else {
        return false;
    };

    match (l_maj, l_min, l_pat).cmp(&(c_maj, c_min, c_pat)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => c_pre && !l_pre,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions_correctly() {
        assert!(is_newer_version("0.9.1", "v0.9.2"));
        assert!(is_newer_version("0.9.1", "0.10.0"));
        assert!(is_newer_version("0.9.1", "v1.0.0"));
        assert!(is_newer_version("0.9.1-rc1", "0.9.1"));

        assert!(!is_newer_version("0.9.1", "v0.9.1"));
        assert!(!is_newer_version("0.9.1", "0.9.0"));
        assert!(!is_newer_version("0.9.1", "0.9.1-beta1"));
        assert!(!is_newer_version("1.0.0", "0.9.9"));
        assert!(!is_newer_version("0.9.1", "invalid"));
    }

    #[test]
    fn validates_allowed_github_release_urls() {
        assert!(is_allowed_release_url(
            "https://github.com/tetraren/openconnect-tray/releases/tag/v0.9.2"
        ));
        assert!(is_allowed_release_url(REPO_RELEASES_URL));
        assert!(!is_allowed_release_url("http://github.com/tetraren/openconnect-tray"));
        assert!(!is_allowed_release_url("https://evil.example/tetraren/openconnect-tray"));
        assert!(!is_allowed_release_url("https://github.com/other/repo"));
    }

    #[test]
    fn checks_skipped_version_matching_for_app_and_cli() {
        assert!(is_version_skipped(Some("0.9.2"), Some("v0.9.2")));
        assert!(!is_version_skipped(Some("0.9.3"), Some("0.9.2")));
        assert!(is_version_skipped(
            Some("8b5e3c1a99990000111122223333444455556666"),
            Some("8b5e3c1a")
        ));
        assert!(!is_version_skipped(
            Some("deadbeef99990000111122223333444455556666"),
            Some("8b5e3c1a")
        ));
    }
}
