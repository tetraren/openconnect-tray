use anyhow::{anyhow, Result};

const TARGET_PREFIX: &str = "openconnect-tray";
const LEGACY_TARGET_PREFIX: &str = "openconnect-anyconnect-gui";

#[derive(Debug, Clone, Copy)]
pub enum SecretKind {
    VpnPassword,
    KeyPassword,
}

impl SecretKind {
    fn suffix(self) -> &'static str {
        match self {
            SecretKind::VpnPassword => "vpn_password",
            SecretKind::KeyPassword => "key_password",
        }
    }
}

fn target_name_with_prefix(prefix: &str, profile_id: &str, kind: SecretKind) -> String {
    format!("{}:{}:{}", prefix, profile_id, kind.suffix())
}

fn target_name(profile_id: &str, kind: SecretKind) -> String {
    target_name_with_prefix(TARGET_PREFIX, profile_id, kind)
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
        CRED_TYPE_GENERIC,
    };

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn set_secret(profile_id: &str, kind: SecretKind, username: &str, secret: &str) -> Result<()> {
        let target = target_name(profile_id, kind);
        let mut target_w = to_wide(&target);
        let mut user_w = to_wide(if username.is_empty() { "openconnect" } else { username });
        let mut secret_bytes = secret.as_bytes().to_vec();

        let cred = CREDENTIALW {
            Flags: Default::default(),
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target_w.as_mut_ptr()),
            Comment: PWSTR::null(),
            LastWritten: Default::default(),
            CredentialBlobSize: secret_bytes.len() as u32,
            CredentialBlob: secret_bytes.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: std::ptr::null_mut(),
            TargetAlias: PWSTR::null(),
            UserName: PWSTR(user_w.as_mut_ptr()),
        };

        unsafe {
            CredWriteW(&cred, 0).map_err(|e| anyhow!("CredWriteW failed: {}", e))?;
        }
        Ok(())
    }

    fn read_target(target: &str) -> Option<String> {
        let target_w = to_wide(target);
        let mut pcred: *mut CREDENTIALW = std::ptr::null_mut();

        let res = unsafe { CredReadW(PCWSTR(target_w.as_ptr()), CRED_TYPE_GENERIC, 0, &mut pcred) };
        if res.is_err() {
            return None;
        }

        let secret = unsafe {
            let cred = &*pcred;
            let val = if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                String::new()
            } else {
                let slice = std::slice::from_raw_parts(
                    cred.CredentialBlob,
                    cred.CredentialBlobSize as usize,
                );
                String::from_utf8_lossy(slice).to_string()
            };
            CredFree(pcred as *const _);
            val
        };

        Some(secret)
    }

    pub fn get_secret(profile_id: &str, kind: SecretKind) -> Result<Option<String>> {
        let primary = target_name(profile_id, kind);
        if let Some(val) = read_target(&primary) {
            return Ok(Some(val));
        }
        // Backwards-compatible fallback for credentials saved under previous name
        let legacy = target_name_with_prefix(LEGACY_TARGET_PREFIX, profile_id, kind);
        Ok(read_target(&legacy))
    }

    pub fn delete_secret(profile_id: &str, kind: SecretKind) -> Result<()> {
        for prefix in [TARGET_PREFIX, LEGACY_TARGET_PREFIX] {
            let target = target_name_with_prefix(prefix, profile_id, kind);
            let target_w = to_wide(&target);
            let _ = unsafe { CredDeleteW(PCWSTR(target_w.as_ptr()), CRED_TYPE_GENERIC, 0) };
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod win_impl {
    use super::*;
    pub fn set_secret(_profile_id: &str, _kind: SecretKind, _username: &str, _secret: &str) -> Result<()> {
        Err(anyhow!("Windows Credential Manager is only supported on Windows"))
    }
    pub fn get_secret(_profile_id: &str, _kind: SecretKind) -> Result<Option<String>> {
        Ok(None)
    }
    pub fn delete_secret(_profile_id: &str, _kind: SecretKind) -> Result<()> {
        Ok(())
    }
}

pub fn set_secret(profile_id: &str, kind: SecretKind, username: &str, secret: &str) -> Result<()> {
    if secret.is_empty() {
        return delete_secret(profile_id, kind);
    }
    win_impl::set_secret(profile_id, kind, username, secret)
}

pub fn get_secret(profile_id: &str, kind: SecretKind) -> Result<Option<String>> {
    win_impl::get_secret(profile_id, kind)
}

pub fn delete_secret(profile_id: &str, kind: SecretKind) -> Result<()> {
    win_impl::delete_secret(profile_id, kind)
}

pub fn has_secret(profile_id: &str, kind: SecretKind) -> bool {
    matches!(get_secret(profile_id, kind), Ok(Some(s)) if !s.is_empty())
}

pub fn delete_profile_secrets(profile_id: &str) {
    let _ = delete_secret(profile_id, SecretKind::VpnPassword);
    let _ = delete_secret(profile_id, SecretKind::KeyPassword);
}
