use crate::models::RoutingMode;
use crate::nrpt;
use crate::routes::{compute_allowed_routes, parse_routes_txt, Ipv4Cidr};
use crate::storage;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveSessionState {
    pub session_id: String,
    pub profile_id: String,
    pub tundev: String,
    pub tunidx: Option<u32>,
    pub internal_ip: String,
    pub vpn_gateway: Option<String>,
    pub orig_gateway: Option<String>,
    pub orig_if_index: Option<u32>,
    pub added_gateway_host_route: bool,
    pub added_routes: Vec<String>,
    pub added_default_route: bool,
    pub applied_interface_dns: bool,
    pub nrpt_domains: Vec<String>,
}

pub fn active_session_path(root: &Path) -> PathBuf {
    storage::state_dir(root).join("active-session.json")
}

fn run_hidden(program: &str, args: &[&str]) -> Result<(bool, String)> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = cmd
        .output()
        .with_context(|| format!("failed to spawn {} {:?}", program, args))?;
    let mut combined = String::from_utf8_lossy(&output.stdout).to_string();
    let err = String::from_utf8_lossy(&output.stderr);
    if !err.trim().is_empty() {
        combined.push(' ');
        combined.push_str(&err);
    }
    Ok((output.status.success(), combined.trim().to_string()))
}

/// Finds the current default IPv4 gateway and interface index (lowest metric route for 0.0.0.0/0).
fn detect_default_gateway() -> Option<(String, u32)> {
    let ps = "Get-NetRoute -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue | Sort-Object { $_.RouteMetric + $_.InterfaceMetric } | Select-Object -First 1 | ForEach-Object { \"$($_.NextHop)|$($_.InterfaceIndex)\" }";
    if let Ok((true, out)) = run_hidden("powershell.exe", &["-NoProfile", "-Command", ps]) {
        let line = out.lines().next().unwrap_or("").trim();
        if let Some((gw, idx)) = line.split_once('|') {
            if let Ok(if_idx) = idx.trim().parse::<u32>() {
                if !gw.trim().is_empty() && gw.trim() != "0.0.0.0" {
                    return Some((gw.trim().to_string(), if_idx));
                }
            }
        }
    }
    None
}

fn resolve_tun_index(tundev: &str) -> Option<u32> {
    if let Ok(raw) = std::env::var("TUNIDX") {
        if let Ok(idx) = raw.trim().parse::<u32>() {
            return Some(idx);
        }
    }
    if tundev.is_empty() {
        return None;
    }
    let escaped = tundev.replace('\'', "''");
    let ps = format!(
        "(Get-NetAdapter -Name '{}' -ErrorAction SilentlyContinue).ifIndex",
        escaped
    );
    if let Ok((true, out)) = run_hidden("powershell.exe", &["-NoProfile", "-Command", &ps]) {
        if let Ok(idx) = out.trim().parse::<u32>() {
            return Some(idx);
        }
    }
    None
}

fn parse_server_split_inc() -> Vec<Ipv4Cidr> {
    let count: usize = std::env::var("CISCO_SPLIT_INC")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let mut out = Vec::new();
    for i in 0..count {
        let addr_var = format!("CISCO_SPLIT_INC_{}_ADDR", i);
        let masklen_var = format!("CISCO_SPLIT_INC_{}_MASKLEN", i);
        let mask_var = format!("CISCO_SPLIT_INC_{}_MASK", i);

        let Ok(addr_str) = std::env::var(&addr_var) else {
            continue;
        };
        let Ok(ip) = addr_str.trim().parse::<Ipv4Addr>() else {
            continue;
        };

        let cidr = if let Ok(ml) = std::env::var(&masklen_var) {
            ml.trim()
                .parse::<u8>()
                .ok()
                .and_then(|p| Ipv4Cidr::new(ip, p))
        } else if let Ok(m) = std::env::var(&mask_var) {
            m.trim()
                .parse::<Ipv4Addr>()
                .ok()
                .and_then(|mask| Ipv4Cidr::from_addr_and_mask(ip, mask))
        } else {
            Ipv4Cidr::new(ip, 32)
        };

        if let Some(c) = cidr {
            if !out.contains(&c) {
                out.push(c);
            }
        }
    }
    out
}

fn collect_server_dns_domains() -> Vec<String> {
    let mut raw_tokens = Vec::new();
    if let Ok(split_dns) = std::env::var("CISCO_SPLIT_DNS") {
        raw_tokens.push(split_dns);
    }
    if let Ok(def_dom) = std::env::var("CISCO_DEF_DOMAIN") {
        raw_tokens.push(def_dom);
    }
    let joined = raw_tokens.join(" ");
    storage::parse_dns_domains(&joined)
}

fn collect_dns_servers() -> Vec<String> {
    let Ok(raw) = std::env::var("INTERNAL_IP4_DNS") else {
        return Vec::new();
    };
    raw.split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter_map(|t| {
            let trimmed = t.trim();
            trimmed.parse::<Ipv4Addr>().ok().map(|ip| ip.to_string())
        })
        .collect()
}

fn add_vpn_route(cidr: Ipv4Cidr, tunidx: u32, internal_ip: &str, metric: u32) -> Result<()> {
    let cidr_str = cidr.to_string();
    let if_arg = format!("interface={}", tunidx);
    let metric_arg = format!("metric={}", metric);
    let (ok, _) = run_hidden(
        "netsh",
        &[
            "interface",
            "ipv4",
            "add",
            "route",
            &cidr_str,
            &if_arg,
            "nexthop=0.0.0.0",
            &metric_arg,
            "store=active",
        ],
    )?;
    if ok {
        return Ok(());
    }

    // Fallback for TAP-Windows adapters that require a nexthop IP
    let net = cidr.network_addr().to_string();
    let mask = cidr.mask_addr().to_string();
    let if_str = tunidx.to_string();
    let m_str = metric.to_string();
    let (ok2, out2) = run_hidden(
        "route",
        &[
            "add",
            &net,
            "mask",
            &mask,
            internal_ip,
            "metric",
            &m_str,
            "if",
            &if_str,
        ],
    )?;
    if !ok2 {
        return Err(anyhow!("route add {} failed: {}", cidr_str, out2));
    }
    Ok(())
}

fn delete_vpn_route(cidr_str: &str, tunidx: Option<u32>) {
    if let Some(idx) = tunidx {
        let if_arg = format!("interface={}", idx);
        let _ = run_hidden(
            "netsh",
            &[
                "interface",
                "ipv4",
                "delete",
                "route",
                cidr_str,
                &if_arg,
                "store=active",
            ],
        );
    }
    if let Some(cidr) = Ipv4Cidr::parse(cidr_str) {
        let net = cidr.network_addr().to_string();
        let mask = cidr.mask_addr().to_string();
        let _ = run_hidden("route", &["delete", &net, "mask", &mask]);
    }
}

fn save_session_state(root: &Path, state: &ActiveSessionState) -> Result<()> {
    storage::ensure_layout(root)?;
    let path = active_session_path(root);
    fs::write(&path, serde_json::to_string_pretty(state)?)?;
    Ok(())
}

/// Entry point when invoked as `openconnect-tray.exe --vpnc-script-helper`.
pub fn run_helper_from_env() -> Result<()> {
    let reason = std::env::var("reason").unwrap_or_default();
    let root = std::env::var("OCGUI_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| storage::portable_root().unwrap_or_else(|_| PathBuf::from(".")));
    let profile_id = std::env::var("OCGUI_PROFILE_ID").unwrap_or_default();
    let session_id = std::env::var("OCGUI_SESSION_ID").unwrap_or_else(|_| "default".to_string());

    println!("[vpnc-script] reason={}", reason);

    match reason.as_str() {
        "pre-init" => Ok(()),
        "connect" | "reconnect" => handle_connect(&root, &profile_id, &session_id),
        "disconnect" => {
            let logs = rollback_active_session(&root);
            for l in logs {
                println!("[vpnc-script] {}", l);
            }
            Ok(())
        }
        "attempt-reconnect" => {
            println!("[vpnc-script] Переподключение туннеля...");
            Ok(())
        }
        other => {
            println!("[vpnc-script] Неизвестный reason='{}' (пропущено)", other);
            Ok(())
        }
    }
}

fn handle_connect(root: &Path, profile_id: &str, session_id: &str) -> Result<()> {
    let profile = storage::load_profile(root, profile_id)
        .with_context(|| format!("loading profile '{}'", profile_id))?;

    let tundev = std::env::var("TUNDEV").unwrap_or_default();
    let internal_ip = std::env::var("INTERNAL_IP4_ADDRESS").unwrap_or_default();
    let netmask = std::env::var("INTERNAL_IP4_NETMASK")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "255.255.255.255".to_string());
    let vpn_gateway = std::env::var("VPNGATEWAY")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let tunidx = resolve_tun_index(&tundev);

    println!(
        "[vpnc-script] Интерфейс='{}' (idx={:?}), VPN IP={}/{}, шлюз={:?}",
        tundev, tunidx, internal_ip, netmask, vpn_gateway
    );

    let orig_gw = detect_default_gateway();

    let mut state = ActiveSessionState {
        session_id: session_id.to_string(),
        profile_id: profile_id.to_string(),
        tundev: tundev.clone(),
        tunidx,
        internal_ip: internal_ip.clone(),
        vpn_gateway: vpn_gateway.clone(),
        orig_gateway: orig_gw.as_ref().map(|(g, _)| g.clone()),
        orig_if_index: orig_gw.as_ref().map(|(_, i)| *i),
        added_gateway_host_route: false,
        added_routes: Vec::new(),
        added_default_route: false,
        applied_interface_dns: false,
        nrpt_domains: Vec::new(),
    };

    // Persist initial state BEFORE modifying system routes/DNS for crash-safe rollback.
    save_session_state(root, &state)?;

    // 1. Protect VPN gateway route via original default gateway
    if let (Some(gw_ip), Some((orig_nexthop, orig_if))) = (&vpn_gateway, &orig_gw) {
        if gw_ip.parse::<Ipv4Addr>().is_ok() {
            let orig_if_str = orig_if.to_string();
            let (ok, _) = run_hidden(
                "route",
                &[
                    "add",
                    gw_ip,
                    "mask",
                    "255.255.255.255",
                    orig_nexthop,
                    "if",
                    &orig_if_str,
                ],
            )?;
            if ok {
                state.added_gateway_host_route = true;
                let _ = save_session_state(root, &state);
            }
        }
    }

    // 2. Configure tunnel interface IP & MTU (prefer numeric TUNIDX over localized TUNDEV name!)
    let tunidx_resolved = tunidx.or_else(|| resolve_tun_index(&tundev));
    state.tunidx = tunidx_resolved;

    let netsh_if_target: Option<String> = tunidx_resolved
        .map(|i| i.to_string())
        .or_else(|| {
            if tundev.is_empty() {
                None
            } else {
                Some(format!("name={}", tundev))
            }
        });

    if let Some(if_target) = &netsh_if_target {
        if !internal_ip.is_empty() {
            let (ok, out) = run_hidden(
                "netsh",
                &[
                    "interface",
                    "ip",
                    "set",
                    "address",
                    if_target,
                    "static",
                    &internal_ip,
                    &netmask,
                    "store=active",
                ],
            )?;
            if !ok {
                println!("[vpnc-script] Предупреждение назначения IP ({}): {}", if_target, out);
            }
        }
    }

    if let (Some(idx), Ok(mtu)) = (tunidx_resolved, std::env::var("INTERNAL_IP4_MTU")) {
        if !mtu.trim().is_empty() {
            let idx_str = idx.to_string();
            let mtu_arg = format!("mtu={}", mtu.trim());
            let _ = run_hidden(
                "netsh",
                &[
                    "interface",
                    "ipv4",
                    "set",
                    "subinterface",
                    &idx_str,
                    &mtu_arg,
                    "store=active",
                ],
            );
        }
    }

    // 3. Configure routing
    let server_split_inc = parse_server_split_inc();
    if let Some(idx) = tunidx_resolved {
        match profile.routing_mode {
            RoutingMode::Server => {
                if server_split_inc.is_empty() {
                    println!("[vpnc-script] Режим: Серверная маршрутизация (full tunnel 0.0.0.0/0)");
                    let default_cidr = Ipv4Cidr::parse("0.0.0.0/0").unwrap();
                    if let Err(e) = add_vpn_route(default_cidr, idx, &internal_ip, 5) {
                        println!("[vpnc-script] Предупреждение маршрута 0.0.0.0/0: {}", e);
                    } else {
                        state.added_default_route = true;
                        state.added_routes.push("0.0.0.0/0".to_string());
                    }
                } else {
                    println!(
                        "[vpnc-script] Режим: Серверная маршрутизация ({} сетей от сервера)",
                        server_split_inc.len()
                    );
                    for cidr in &server_split_inc {
                        if let Err(e) = add_vpn_route(*cidr, idx, &internal_ip, 15) {
                            println!("[vpnc-script] Ошибка добавления маршрута {}: {}", cidr, e);
                        } else {
                            state.added_routes.push(cidr.to_string());
                        }
                    }
                }
            }
            RoutingMode::AllowedOnly => {
                let routes_text = storage::read_routes_text(root, profile_id).unwrap_or_default();
                let (desired, parse_warnings) = parse_routes_txt(&routes_text);
                for w in parse_warnings {
                    println!("[vpnc-script] {}", w);
                }

                let (final_routes, policy_notes) =
                    compute_allowed_routes(&desired, &server_split_inc, profile.enforce_server_policy);
                for note in policy_notes {
                    println!("[vpnc-script] {}", note);
                }

                println!(
                    "[vpnc-script] Режим: Только разрешённые сети (применяется {} маршрутов из routes.txt)",
                    final_routes.len()
                );

                for cidr in &final_routes {
                    if let Err(e) = add_vpn_route(*cidr, idx, &internal_ip, 15) {
                        println!("[vpnc-script] Ошибка маршрута {}: {}", cidr, e);
                    } else {
                        state.added_routes.push(cidr.to_string());
                    }
                }
            }
        }
    } else {
        println!("[vpnc-script] ОШИБКА: не удалось определить InterfaceIndex для '{}'", tundev);
    }

    let _ = save_session_state(root, &state);

    // 4. Configure DNS / Split DNS (NRPT)
    let dns_servers = collect_dns_servers();
    if profile.split_dns {
        // Keep VPN interface itself free of global DNS so normal internet traffic stays local.
        if let Some(if_target) = &netsh_if_target {
            let _ = run_hidden(
                "netsh",
                &[
                    "interface",
                    "ip",
                    "set",
                    "dnsservers",
                    if_target,
                    "source=dhcp",
                ],
            );
        }

        let mut domains = collect_server_dns_domains();
        let manual_text = storage::read_dns_domains_text(root, profile_id).unwrap_or_default();
        for d in storage::parse_dns_domains(&manual_text) {
            if !domains.contains(&d) {
                domains.push(d);
            }
        }

        if dns_servers.is_empty() {
            println!("[vpnc-script] Split DNS: сервер не передал INTERNAL_IP4_DNS");
        } else if domains.is_empty() {
            println!(
                "[vpnc-script] Split DNS: домены не заданы ни сервером, ни в dns-domains.txt (NRPT не применён, системный DNS не изменён)"
            );
        } else {
            match nrpt::apply_split_dns(session_id, &domains, &dns_servers) {
                Ok(keys) => {
                    state.nrpt_domains = domains.clone();
                    println!(
                        "[vpnc-script] Split DNS (NRPT): применено {} правил ({}) -> DNS [{}]",
                        keys.len(),
                        domains.join(", "),
                        dns_servers.join(", ")
                    );
                }
                Err(e) => {
                    println!("[vpnc-script] Ошибка применения NRPT Split DNS: {}", e);
                }
            }
        }
    } else if !dns_servers.is_empty() {
        if let Some(if_target) = &netsh_if_target {
            let addr_arg = format!("address={}", dns_servers[0]);
            let _ = run_hidden(
                "netsh",
                &[
                    "interface",
                    "ip",
                    "set",
                    "dnsservers",
                    if_target,
                    "source=static",
                    &addr_arg,
                    "validate=no",
                ],
            );
            for extra in dns_servers.iter().skip(1) {
                let extra_arg = format!("address={}", extra);
                let _ = run_hidden(
                    "netsh",
                    &[
                        "interface",
                        "ip",
                        "add",
                        "dnsservers",
                        if_target,
                        &extra_arg,
                        "validate=no",
                    ],
                );
            }
            state.applied_interface_dns = true;
            nrpt::flush_dns_cache();
            println!(
                "[vpnc-script] DNS назначен на интерфейс ({}): {}",
                if_target,
                dns_servers.join(", ")
            );
        }
    }

    let _ = save_session_state(root, &state);
    Ok(())
}

/// Rolls back any routes and NRPT rules from `active-session.json` (plus orphaned NRPT keys).
/// Safe to call both on normal disconnect and on startup after an unexpected crash.
pub fn rollback_active_session(root: &Path) -> Vec<String> {
    let mut logs = Vec::new();
    let path = active_session_path(root);

    if path.exists() {
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(state) = serde_json::from_str::<ActiveSessionState>(&raw) {
                if !state.added_routes.is_empty() {
                    for r in &state.added_routes {
                        delete_vpn_route(r, state.tunidx);
                    }
                    logs.push(format!(
                        "Удалено маршрутов VPN: {}",
                        state.added_routes.len()
                    ));
                }
                if state.added_gateway_host_route {
                    if let Some(gw) = &state.vpn_gateway {
                        let _ = run_hidden("route", &["delete", gw, "mask", "255.255.255.255"]);
                        logs.push(format!("Удалён host-маршрут к шлюзу {}", gw));
                    }
                }
                if state.applied_interface_dns {
                    let target = state.tunidx.map(|i| i.to_string()).or_else(|| {
                        if state.tundev.is_empty() {
                            None
                        } else {
                            Some(format!("name={}", state.tundev))
                        }
                    });
                    if let Some(if_target) = target {
                        let _ = run_hidden(
                            "netsh",
                            &[
                                "interface",
                                "ip",
                                "set",
                                "dnsservers",
                                &if_target,
                                "source=dhcp",
                            ],
                        );
                        logs.push(format!("Восстановлен DNS интерфейса ({})", if_target));
                    }
                }
            }
        }
        let _ = fs::remove_file(&path);
    }

    match nrpt::cleanup_all_nrpt_rules() {
        Ok(n) if n > 0 => {
            logs.push(format!("Удалено NRPT-правил Split DNS: {}", n));
        }
        Ok(_) => {}
        Err(e) => {
            logs.push(format!("Предупреждение очистки NRPT: {}", e));
        }
    }

    nrpt::flush_dns_cache();
    logs
}
