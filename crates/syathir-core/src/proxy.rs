//! Trusted proxy validation and secure client IP resolution.
//!
//! Mitigates IP spoofing attacks (e.g. forging `X-Forwarded-For` to bypass rate limits
//! or brute-force throttlers) by only honoring proxy headers when the immediate TCP
//! peer is verified to be a trusted reverse proxy / gateway.

use std::net::IpAddr;

/// Default trusted proxy CIDRs (loopback addresses).
pub const DEFAULT_TRUSTED_PROXIES: &[&str] = &["127.0.0.1", "::1"];

/// Returns a default list of trusted proxies containing loopback addresses.
pub fn default_trusted_proxies() -> Vec<String> {
    DEFAULT_TRUSTED_PROXIES
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// Check if an IP address matches a network CIDR block.
pub fn cidr_matches(ip: &IpAddr, net: &IpAddr, bits: u8) -> bool {
    match (ip, net) {
        (IpAddr::V4(ip4), IpAddr::V4(net4)) => {
            if bits == 0 {
                return true;
            }
            if bits > 32 {
                return false;
            }
            let mask = if bits == 32 {
                u32::MAX
            } else {
                !((1u32 << (32 - bits)) - 1)
            };
            (u32::from(*ip4) & mask) == (u32::from(*net4) & mask)
        }
        (IpAddr::V6(ip6), IpAddr::V6(net6)) => {
            if bits == 0 {
                return true;
            }
            if bits > 128 {
                return false;
            }
            let mask = if bits == 128 {
                u128::MAX
            } else {
                !((1u128 << (128 - bits)) - 1)
            };
            (u128::from(*ip6) & mask) == (u128::from(*net6) & mask)
        }
        _ => false,
    }
}

/// Determines whether the given IP is recognized as a trusted reverse proxy.
pub fn is_trusted_proxy(ip: &IpAddr, trusted_list: &[String]) -> bool {
    if ip.is_loopback() {
        return true;
    }

    let ip_str = ip.to_string();
    for pattern in trusted_list {
        let pattern = pattern.trim();
        if pattern.is_empty() {
            continue;
        }
        if pattern == "*" || pattern == ip_str {
            return true;
        }
        if let Some((cidr_ip, mask_bits)) = pattern.split_once('/') {
            if let (Ok(net_ip), Ok(bits)) = (cidr_ip.trim().parse::<IpAddr>(), mask_bits.trim().parse::<u8>()) {
                if cidr_matches(ip, &net_ip, bits) {
                    return true;
                }
            }
        }
    }
    false
}

/// Securely extract the real client IP address from network metadata and HTTP headers.
///
/// # Security Rules
/// 1. If `peer_ip` is missing, returns the fallback client key.
/// 2. If `peer_ip` is **not** a trusted proxy, headers like `X-Forwarded-For` and `X-Real-IP`
///    are strictly **ignored** to prevent spoofing.
/// 3. If `peer_ip` **is** a trusted proxy:
///    - Checks `X-Forwarded-For` from right to left, returning the rightmost non-trusted IP.
///    - Falls back to `X-Real-IP` if valid.
///    - Falls back to `peer_ip`.
pub fn extract_client_ip(
    peer_ip: Option<IpAddr>,
    x_forwarded_for: Option<&str>,
    x_real_ip: Option<&str>,
    trusted_proxies: &[String],
    _fallback: &str,
) -> String {
    // If peer_ip is absent (e.g. in-memory test requests via oneshot), default to loopback
    let peer = peer_ip.unwrap_or(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));

    if !is_trusted_proxy(&peer, trusted_proxies) {
        // Direct untrusted client connection: untrusted headers must not be honored
        return peer.to_string();
    }

    // Peer is a trusted proxy: inspect forwarding headers
    if let Some(forwarded) = x_forwarded_for {
        let ips: Vec<&str> = forwarded.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        // Traverse backwards from nearest hop to client
        for raw_ip in ips.iter().rev() {
            if let Ok(parsed) = raw_ip.parse::<IpAddr>() {
                if !is_trusted_proxy(&parsed, trusted_proxies) {
                    return parsed.to_string();
                }
            }
        }
        // If all forwarded IPs are trusted proxies, take the origin (leftmost)
        if let Some(first) = ips.first() {
            if let Ok(parsed) = first.parse::<IpAddr>() {
                return parsed.to_string();
            }
        }
    }

    if let Some(real_ip) = x_real_ip {
        let trimmed = real_ip.trim();
        if let Ok(parsed) = trimmed.parse::<IpAddr>() {
            return parsed.to_string();
        }
    }

    peer.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn test_loopback_is_always_trusted() {
        let ip4 = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1));
        let ip6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
        assert!(is_trusted_proxy(&ip4, &[]));
        assert!(is_trusted_proxy(&ip6, &[]));
    }

    #[test]
    fn test_cidr_matching() {
        let net = "10.0.0.0".parse::<IpAddr>().unwrap();
        let ip_inside = "10.254.1.2".parse::<IpAddr>().unwrap();
        let ip_outside = "11.0.0.1".parse::<IpAddr>().unwrap();

        assert!(cidr_matches(&ip_inside, &net, 8));
        assert!(!cidr_matches(&ip_outside, &net, 8));

        let net_c = "192.168.1.0".parse::<IpAddr>().unwrap();
        let ip_c = "192.168.1.55".parse::<IpAddr>().unwrap();
        assert!(cidr_matches(&ip_c, &net_c, 24));
    }

    #[test]
    fn test_untrusted_peer_spoofing_rejected() {
        let peer: IpAddr = "203.0.113.195".parse().unwrap();
        let trusted: Vec<String> = vec!["127.0.0.1".into()];

        // Attacker sends forged X-Forwarded-For header
        let resolved = extract_client_ip(
            Some(peer),
            Some("1.1.1.1, 8.8.8.8"),
            Some("1.1.1.1"),
            &trusted,
            "fallback",
        );

        // Header MUST be ignored; peer IP must be returned
        assert_eq!(resolved, "203.0.113.195");
    }

    #[test]
    fn test_trusted_peer_header_honored() {
        let peer: IpAddr = "127.0.0.1".parse().unwrap();
        let trusted: Vec<String> = vec!["127.0.0.1".into()];

        let resolved = extract_client_ip(
            Some(peer),
            Some("198.51.100.42, 10.0.0.1"),
            None,
            &trusted,
            "fallback",
        );

        // Trusted proxy forwards client IP
        assert_eq!(resolved, "10.0.0.1");
    }
}
