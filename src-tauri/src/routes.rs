use serde::{Deserialize, Serialize};
use std::fmt;
use std::net::Ipv4Addr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Ipv4Cidr {
    pub network: u32,
    pub prefix: u8,
}

impl Ipv4Cidr {
    pub fn new(ip: Ipv4Addr, prefix: u8) -> Option<Self> {
        if prefix > 32 {
            return None;
        }
        let mask = prefix_to_mask(prefix);
        let network = u32::from(ip) & mask;
        Some(Self { network, prefix })
    }

    pub fn from_addr_and_mask(ip: Ipv4Addr, mask: Ipv4Addr) -> Option<Self> {
        let m = u32::from(mask);
        let prefix = mask_to_prefix(m)?;
        Self::new(ip, prefix)
    }

    pub fn parse(s: &str) -> Option<Self> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some((ip_part, prefix_part)) = trimmed.split_once('/') {
            let ip: Ipv4Addr = ip_part.trim().parse().ok()?;
            let prefix: u8 = prefix_part.trim().parse().ok()?;
            Self::new(ip, prefix)
        } else {
            let ip: Ipv4Addr = trimmed.parse().ok()?;
            Self::new(ip, 32)
        }
    }

    pub fn mask(self) -> u32 {
        prefix_to_mask(self.prefix)
    }

    pub fn mask_addr(self) -> Ipv4Addr {
        Ipv4Addr::from(self.mask())
    }

    pub fn network_addr(self) -> Ipv4Addr {
        Ipv4Addr::from(self.network)
    }

    pub fn is_default_route(self) -> bool {
        self.prefix == 0
    }

    pub fn contains(self, other: Ipv4Cidr) -> bool {
        if self.prefix > other.prefix {
            return false;
        }
        let mask = self.mask();
        (other.network & mask) == self.network
    }

    /// Returns the intersection of two CIDRs if they overlap.
    pub fn intersect(self, other: Ipv4Cidr) -> Option<Ipv4Cidr> {
        if self.contains(other) {
            Some(other)
        } else if other.contains(self) {
            Some(self)
        } else {
            None
        }
    }
}

impl fmt::Display for Ipv4Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.network_addr(), self.prefix)
    }
}

pub fn prefix_to_mask(prefix: u8) -> u32 {
    if prefix == 0 {
        0
    } else if prefix >= 32 {
        u32::MAX
    } else {
        !0u32 << (32 - prefix)
    }
}

pub fn mask_to_prefix(mask: u32) -> Option<u8> {
    if mask == 0 {
        return Some(0);
    }
    let leading = mask.leading_ones();
    let expected = if leading == 32 {
        u32::MAX
    } else {
        !0u32 << (32 - leading)
    };
    if mask == expected {
        Some(leading as u8)
    } else {
        None
    }
}

/// Parses `routes.txt` content into a deduplicated list of IPv4 CIDRs and line warnings.
pub fn parse_routes_txt(content: &str) -> (Vec<Ipv4Cidr>, Vec<String>) {
    let mut routes = Vec::new();
    let mut warnings = Vec::new();

    for (idx, line) in content.lines().enumerate() {
        let stripped = line.split('#').next().unwrap_or("").trim();
        if stripped.is_empty() {
            continue;
        }
        match Ipv4Cidr::parse(stripped) {
            Some(cidr) => {
                if !routes.contains(&cidr) {
                    routes.push(cidr);
                }
            }
            None => {
                warnings.push(format!(
                    "Строка {}: некорректный CIDR '{}' (пропущено)",
                    idx + 1,
                    stripped
                ));
            }
        }
    }

    (routes, warnings)
}

/// Computes the final routes for `AllowedOnly` mode.
/// - Always excludes `0.0.0.0/0` (default route).
/// - When `enforce_server_policy` is true and the server sent explicit `CISCO_SPLIT_INC` routes
///   (not a full-tunnel `0.0.0.0/0`), narrows/filters `desired` routes to stay strictly within
///   what the corporate server permitted.
pub fn compute_allowed_routes(
    desired: &[Ipv4Cidr],
    server_allowed: &[Ipv4Cidr],
    enforce_server_policy: bool,
) -> (Vec<Ipv4Cidr>, Vec<String>) {
    let mut out = Vec::new();
    let mut notes = Vec::new();

    let server_is_full_tunnel =
        server_allowed.is_empty() || server_allowed.iter().any(|c| c.is_default_route());

    for &want in desired {
        if want.is_default_route() {
            notes.push("0.0.0.0/0 проигнорирован в режиме «Только разрешённые сети»".to_string());
            continue;
        }

        if !enforce_server_policy || server_is_full_tunnel {
            if !out.contains(&want) {
                out.push(want);
            }
            continue;
        }

        let mut matched_any = false;
        for &srv in server_allowed {
            if let Some(inter) = want.intersect(srv) {
                matched_any = true;
                if inter != want {
                    notes.push(format!(
                        "Сеть {} сужена до {} по корпоративной политике сервера",
                        want, inter
                    ));
                }
                if !out.contains(&inter) {
                    out.push(inter);
                }
            }
        }

        if !matched_any {
            notes.push(format!(
                "Сеть {} отклонена: не входит в разрешённые сервером сети",
                want
            ));
        }
    }

    (out, notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_routes_txt_with_comments_and_hosts() {
        let text = r#"
            # Corporate networks
            10.0.0.0/8
            192.168.10.5   # single host
            172.16.5.99/16
            invalid_entry
            10.0.0.0/8
        "#;
        let (routes, warnings) = parse_routes_txt(text);
        assert_eq!(routes.len(), 3);
        assert_eq!(routes[0].to_string(), "10.0.0.0/8");
        assert_eq!(routes[1].to_string(), "192.168.10.5/32");
        assert_eq!(routes[2].to_string(), "172.16.0.0/16");
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn enforces_corporate_policy_intersection() {
        let desired = vec![
            Ipv4Cidr::parse("0.0.0.0/0").unwrap(),
            Ipv4Cidr::parse("10.0.0.0/8").unwrap(),
            Ipv4Cidr::parse("192.168.50.10/32").unwrap(),
            Ipv4Cidr::parse("8.8.8.8/32").unwrap(),
        ];
        let server = vec![
            Ipv4Cidr::parse("10.20.0.0/16").unwrap(),
            Ipv4Cidr::parse("192.168.0.0/16").unwrap(),
        ];
        let (result, notes) = compute_allowed_routes(&desired, &server, true);
        let strs: Vec<String> = result.iter().map(|c| c.to_string()).collect();
        assert_eq!(strs, vec!["10.20.0.0/16", "192.168.50.10/32"]);
        assert_eq!(notes.len(), 3); // 0.0.0.0/0 ignored, 10/8 narrowed, 8.8.8.8 rejected
    }

    #[test]
    fn full_tunnel_server_allows_all_non_default_desired() {
        let desired = vec![
            Ipv4Cidr::parse("10.1.0.0/16").unwrap(),
            Ipv4Cidr::parse("0.0.0.0/0").unwrap(),
        ];
        let server = vec![Ipv4Cidr::parse("0.0.0.0/0").unwrap()];
        let (result, _) = compute_allowed_routes(&desired, &server, true);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].to_string(), "10.1.0.0/16");
    }
}
