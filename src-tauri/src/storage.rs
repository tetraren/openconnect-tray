use crate::models::{GlobalConfig, Profile};
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

/// Returns the portable root directory (the directory containing the running executable,
/// or overridden by `OPENCONNECT_GUI_ROOT` during dev/tests).
pub fn portable_root() -> Result<PathBuf> {
    if let Ok(env_root) = std::env::var("OPENCONNECT_GUI_ROOT") {
        let p = PathBuf::from(env_root);
        if !p.as_os_str().is_empty() {
            return Ok(p);
        }
    }
    let exe = std::env::current_exe().context("failed to determine current_exe")?;
    let dir = exe
        .parent()
        .context("executable has no parent directory")?
        .to_path_buf();

    // During `cargo tauri dev` the binary sits in `src-tauri/target/debug`.
    // Keep portable files in workspace root when running from target/debug.
    if dir.ends_with("target\\debug") || dir.ends_with("target/debug") {
        if let Some(repo_root) = dir.parent().and_then(|p| p.parent()).and_then(|p| p.parent()) {
            return Ok(repo_root.to_path_buf());
        }
    }

    Ok(dir)
}

pub fn config_path(root: &Path) -> PathBuf {
    root.join("config.json")
}

pub fn connection_log_path(root: &Path) -> PathBuf {
    root.join("connection.log")
}

pub fn profiles_dir(root: &Path) -> PathBuf {
    root.join("profiles")
}

pub fn cli_dir(root: &Path) -> PathBuf {
    root.join("cli")
}

pub fn state_dir(root: &Path) -> PathBuf {
    root.join("profiles").join(".state")
}

pub fn profile_dir(root: &Path, profile_id: &str) -> PathBuf {
    profiles_dir(root).join(sanitize_id(profile_id))
}

pub fn profile_json_path(root: &Path, profile_id: &str) -> PathBuf {
    profile_dir(root, profile_id).join("profile.json")
}

pub fn profile_routes_path(root: &Path, profile_id: &str) -> PathBuf {
    profile_dir(root, profile_id).join("routes.txt")
}

pub fn profile_dns_domains_path(root: &Path, profile_id: &str) -> PathBuf {
    profile_dir(root, profile_id).join("dns-domains.txt")
}

pub fn profile_certs_dir(root: &Path, profile_id: &str) -> PathBuf {
    profile_dir(root, profile_id).join("certs")
}

pub fn sanitize_id(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "profile".to_string()
    } else {
        cleaned
    }
}

pub fn ensure_layout(root: &Path) -> Result<()> {
    fs::create_dir_all(profiles_dir(root))?;
    fs::create_dir_all(cli_dir(root))?;
    fs::create_dir_all(state_dir(root))?;
    Ok(())
}

pub fn load_config(root: &Path) -> Result<GlobalConfig> {
    let path = config_path(root);
    if !path.exists() {
        return Ok(GlobalConfig::default());
    }
    let raw = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let cfg: GlobalConfig =
        serde_json::from_str(&raw).with_context(|| format!("parsing {}", path.display()))?;
    Ok(cfg)
}

pub fn save_config(root: &Path, cfg: &GlobalConfig) -> Result<()> {
    ensure_layout(root)?;
    let path = config_path(root);
    let json = serde_json::to_string_pretty(cfg)?;
    fs::write(&path, json).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

/// Resolves the openconnect.exe path.
/// If `cfg.openconnect_path` is empty, defaults to `<root>/cli/openconnect.exe`.
/// Relative paths are resolved against `root`.
pub fn resolve_openconnect_path(root: &Path, cfg: &GlobalConfig) -> PathBuf {
    let raw = cfg.openconnect_path.trim();
    if raw.is_empty() {
        return cli_dir(root).join("openconnect.exe");
    }
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        p
    } else {
        root.join(p)
    }
}

/// Resolves a profile-relative or root-relative or absolute file path.
pub fn resolve_profile_file(root: &Path, profile_id: &str, raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let p = PathBuf::from(trimmed);
    if p.is_absolute() {
        return Some(p);
    }
    let in_profile = profile_dir(root, profile_id).join(&p);
    if in_profile.exists() {
        return Some(in_profile);
    }
    let in_root = root.join(&p);
    if in_root.exists() {
        return Some(in_root);
    }
    Some(in_profile)
}

pub fn list_profiles(root: &Path) -> Result<Vec<Profile>> {
    ensure_layout(root)?;
    let dir = profiles_dir(root);
    let mut out = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let pjson = path.join("profile.json");
        if !pjson.exists() {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&pjson) {
            if let Ok(profile) = serde_json::from_str::<Profile>(&raw) {
                out.push(profile);
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(out)
}

pub fn load_profile(root: &Path, profile_id: &str) -> Result<Profile> {
    let path = profile_json_path(root, profile_id);
    let raw = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let profile: Profile =
        serde_json::from_str(&raw).with_context(|| format!("parsing {}", path.display()))?;
    Ok(profile)
}

pub fn save_profile(root: &Path, profile: &Profile) -> Result<()> {
    let pdir = profile_dir(root, &profile.id);
    fs::create_dir_all(pdir.join("certs"))?;

    let routes = profile_routes_path(root, &profile.id);
    if !routes.exists() {
        fs::write(
            &routes,
            "# Список разрешённых сетей (IPv4 CIDR, по одной на строку)\n# Примеры:\n# 10.0.0.0/8\n# 172.16.0.0/12\n# 192.168.100.10/32\n",
        )?;
    }

    let dns = profile_dns_domains_path(root, &profile.id);
    if !dns.exists() {
        fs::write(
            &dns,
            "# Дополнительные домены для Split DNS (по одному на строку, например: .corp.local)\n# Домены от VPN-сервера (CISCO_SPLIT_DNS / CISCO_DEF_DOMAIN) добавляются автоматически.\n",
        )?;
    }

    let json = serde_json::to_string_pretty(profile)?;
    fs::write(profile_json_path(root, &profile.id), json)?;
    Ok(())
}

pub fn delete_profile(root: &Path, profile_id: &str) -> Result<()> {
    let pdir = profile_dir(root, profile_id);
    if pdir.exists() {
        fs::remove_dir_all(&pdir)?;
    }
    Ok(())
}

pub fn read_routes_text(root: &Path, profile_id: &str) -> Result<String> {
    let path = profile_routes_path(root, profile_id);
    if !path.exists() {
        return Ok(String::new());
    }
    Ok(fs::read_to_string(path)?)
}

pub fn write_routes_text(root: &Path, profile_id: &str, content: &str) -> Result<()> {
    let pdir = profile_dir(root, profile_id);
    fs::create_dir_all(&pdir)?;
    fs::write(profile_routes_path(root, profile_id), content)?;
    Ok(())
}

pub fn read_dns_domains_text(root: &Path, profile_id: &str) -> Result<String> {
    let path = profile_dns_domains_path(root, profile_id);
    if !path.exists() {
        return Ok(String::new());
    }
    Ok(fs::read_to_string(path)?)
}

pub fn write_dns_domains_text(root: &Path, profile_id: &str, content: &str) -> Result<()> {
    let pdir = profile_dir(root, profile_id);
    fs::create_dir_all(&pdir)?;
    fs::write(profile_dns_domains_path(root, profile_id), content)?;
    Ok(())
}

pub fn parse_dns_domains(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let stripped = line.split('#').next().unwrap_or("").trim();
        if stripped.is_empty() {
            continue;
        }
        for tok in stripped.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
            let d = tok.trim();
            if !d.is_empty() {
                let normalized = if d.starts_with('.') {
                    d.to_lowercase()
                } else {
                    format!(".{}", d.to_lowercase())
                };
                if !out.contains(&normalized) {
                    out.push(normalized);
                }
            }
        }
    }
    out
}

/// Copies an external file into the profile's `certs/` directory and returns the relative path `certs/<filename>`.
pub fn import_cert_file(root: &Path, profile_id: &str, src: &Path) -> Result<String> {
    let certs = profile_certs_dir(root, profile_id);
    fs::create_dir_all(&certs)?;
    let filename = src
        .file_name()
        .context("source file has no filename")?
        .to_string_lossy()
        .to_string();
    let dst = certs.join(&filename);
    if src != dst {
        fs::copy(src, &dst)
            .with_context(|| format!("copying {} to {}", src.display(), dst.display()))?;
    }
    Ok(format!("certs/{}", filename))
}
