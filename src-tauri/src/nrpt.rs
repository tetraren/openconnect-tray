use anyhow::{anyhow, Result};

pub const NRPT_POLICY_BASE: &str =
    r"SYSTEM\CurrentControlSet\Services\Dnscache\Parameters\DnsPolicyConfig";
pub const NRPT_RULE_PREFIX: &str = "OpenConnectTray-";
const LEGACY_NRPT_RULE_PREFIX: &str = "OpenConnectGUI-";

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{PCSTR, PCWSTR};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegEnumKeyExW, RegOpenKeyExW, RegSetValueExW,
        HKEY, HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, KEY_READ, REG_DWORD, REG_MULTI_SZ,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn to_wide_multi_sz(items: &[&str]) -> Vec<u16> {
        let mut out = Vec::new();
        for item in items {
            out.extend(OsStr::new(item).encode_wide());
            out.push(0);
        }
        out.push(0);
        out
    }

    fn wide_as_bytes(w: &[u16]) -> &[u8] {
        unsafe { std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2) }
    }

    pub fn flush_dns_cache() {
        let dll = to_wide("dnsapi.dll");
        unsafe {
            if let Ok(module) = LoadLibraryW(PCWSTR(dll.as_ptr())) {
                if let Some(proc) =
                    GetProcAddress(module, PCSTR(b"DnsFlushResolverCache\0".as_ptr()))
                {
                    let func: extern "system" fn() -> i32 = std::mem::transmute(proc);
                    let _ = func();
                }
            }
        }
    }

    pub fn cleanup_all_nrpt_rules() -> Result<usize> {
        let base_w = to_wide(NRPT_POLICY_BASE);
        let mut hkey = HKEY::default();
        let open_res = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(base_w.as_ptr()),
                0,
                KEY_READ | KEY_ALL_ACCESS,
                &mut hkey,
            )
        };
        if open_res.is_err() {
            return Ok(0);
        }

        let mut to_delete = Vec::new();
        let mut index = 0u32;
        loop {
            let mut name_buf = vec![0u16; 256];
            let mut name_len = name_buf.len() as u32;
            let res = unsafe {
                RegEnumKeyExW(
                    hkey,
                    index,
                    windows::core::PWSTR(name_buf.as_mut_ptr()),
                    &mut name_len,
                    None,
                    windows::core::PWSTR::null(),
                    None,
                    None,
                )
            };
            if res.is_err() {
                break;
            }
            let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            if name.starts_with(NRPT_RULE_PREFIX) || name.starts_with(LEGACY_NRPT_RULE_PREFIX) {
                to_delete.push(name);
            }
            index += 1;
        }

        let mut deleted = 0usize;
        for sub in to_delete {
            let sub_w = to_wide(&sub);
            if unsafe { RegDeleteTreeW(hkey, PCWSTR(sub_w.as_ptr())) }.is_ok() {
                deleted += 1;
            }
        }

        unsafe {
            let _ = RegCloseKey(hkey);
        }

        if deleted > 0 {
            flush_dns_cache();
        }
        Ok(deleted)
    }

    pub fn apply_split_dns(
        session_id: &str,
        domains: &[String],
        dns_servers: &[String],
    ) -> Result<Vec<String>> {
        let _ = cleanup_all_nrpt_rules();

        if domains.is_empty() || dns_servers.is_empty() {
            return Ok(Vec::new());
        }

        let servers_joined = dns_servers.join(";");
        let servers_w = to_wide(&servers_joined);
        let version: u32 = 2;
        // DNS_CONFIG_GENERIC_DNS_SERVERS = 0x8
        let config_options: u32 = 0x8;

        let mut created_keys = Vec::new();

        for (idx, domain) in domains.iter().enumerate() {
            let norm = if domain.starts_with('.') {
                domain.clone()
            } else {
                format!(".{}", domain)
            };
            let key_name = format!("{}{}-{}", NRPT_RULE_PREFIX, session_id, idx);
            let full_subkey = format!("{}\\{}", NRPT_POLICY_BASE, key_name);
            let full_w = to_wide(&full_subkey);

            let mut hkey = HKEY::default();
            let create_res = unsafe {
                RegCreateKeyExW(
                    HKEY_LOCAL_MACHINE,
                    PCWSTR(full_w.as_ptr()),
                    0,
                    PCWSTR::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_ALL_ACCESS,
                    None,
                    &mut hkey,
                    None,
                )
            };
            if let Err(e) = create_res.ok() {
                return Err(anyhow!(
                    "Не удалось создать NRPT правило в реестре ({}): {}",
                    key_name,
                    e
                ));
            }

            let name_w = to_wide("Name");
            let name_val = to_wide_multi_sz(&[&norm]);
            let ver_w = to_wide("Version");
            let opt_w = to_wide("ConfigOptions");
            let srv_w = to_wide("GenericDNSServers");
            let comment_w = to_wide("Comment");
            let comment_val = to_wide("Managed by openconnect-tray");

            unsafe {
                let _ = RegSetValueExW(
                    hkey,
                    PCWSTR(ver_w.as_ptr()),
                    0,
                    REG_DWORD,
                    Some(&version.to_le_bytes()),
                );
                let _ = RegSetValueExW(
                    hkey,
                    PCWSTR(opt_w.as_ptr()),
                    0,
                    REG_DWORD,
                    Some(&config_options.to_le_bytes()),
                );
                let _ = RegSetValueExW(
                    hkey,
                    PCWSTR(name_w.as_ptr()),
                    0,
                    REG_MULTI_SZ,
                    Some(wide_as_bytes(&name_val)),
                );
                let _ = RegSetValueExW(
                    hkey,
                    PCWSTR(srv_w.as_ptr()),
                    0,
                    REG_SZ,
                    Some(wide_as_bytes(&servers_w)),
                );
                let _ = RegSetValueExW(
                    hkey,
                    PCWSTR(comment_w.as_ptr()),
                    0,
                    REG_SZ,
                    Some(wide_as_bytes(&comment_val)),
                );
                let _ = RegCloseKey(hkey);
            }

            created_keys.push(key_name);
        }

        flush_dns_cache();
        Ok(created_keys)
    }
}

#[cfg(not(windows))]
mod win_impl {
    use super::*;
    pub fn flush_dns_cache() {}
    pub fn cleanup_all_nrpt_rules() -> Result<usize> {
        Ok(0)
    }
    pub fn apply_split_dns(
        _session_id: &str,
        _domains: &[String],
        _dns_servers: &[String],
    ) -> Result<Vec<String>> {
        Err(anyhow!("NRPT Split DNS is only supported on Windows"))
    }
}

pub fn apply_split_dns(
    session_id: &str,
    domains: &[String],
    dns_servers: &[String],
) -> Result<Vec<String>> {
    win_impl::apply_split_dns(session_id, domains, dns_servers)
}

pub fn cleanup_all_nrpt_rules() -> Result<usize> {
    win_impl::cleanup_all_nrpt_rules()
}

pub fn flush_dns_cache() {
    win_impl::flush_dns_cache();
}
