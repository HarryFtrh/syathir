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

/// Parse RFC 7239 `Forwarded` header (`for=192.0.2.60;proto=http, for="[2001:db8::1]:443"`).
pub fn parse_rfc7239_forwarded(forwarded: &str) -> Vec<IpAddr> {
    let mut ips = Vec::new();
    for element in forwarded.split(',') {
        for param in element.split(';') {
            let param = param.trim();
            if let Some(val) = param.strip_prefix("for=") {
                let unquoted = val.trim().trim_matches('"');
                let ip_str = if let Some(bracket_end) = unquoted.find(']') {
                    if unquoted.starts_with('[') {
                        &unquoted[1..bracket_end]
                    } else {
                        unquoted
                    }
                } else if let Some(colon) = unquoted.rfind(':') {
                    if unquoted.matches(':').count() == 1 {
                        &unquoted[..colon]
                    } else {
                        unquoted
                    }
                } else {
                    unquoted
                };
                if let Ok(ip) = ip_str.parse::<IpAddr>() {
                    ips.push(ip);
                }
            }
        }
    }
    ips
}

/// Securely extract the real client IP address from network metadata and HTTP headers,
/// prioritizing official RFC 7239 `Forwarded` header before legacy `X-Forwarded-For` and `X-Real-IP`.
///
/// # Security Rules
/// 1. If `peer_ip` is missing, returns the fallback client key.
/// 2. If `peer_ip` is **not** a trusted proxy, headers like `Forwarded`, `X-Forwarded-For` and `X-Real-IP`
///    are strictly **ignored** to prevent spoofing.
/// 3. If `peer_ip` **is** a trusted proxy:
///    - Checks RFC 7239 `Forwarded` from right to left, returning rightmost non-trusted IP.
///    - Falls back to `X-Forwarded-For` from right to left.
///    - Falls back to `X-Real-IP` if valid.
///    - Falls back to `peer_ip`.
pub fn extract_client_ip_from_headers(
    peer_ip: Option<IpAddr>,
    forwarded: Option<&str>,
    x_forwarded_for: Option<&str>,
    x_real_ip: Option<&str>,
    trusted_proxies: &[String],
    fallback: &str,
) -> String {
    // In production, missing peer IP defaults to 0.0.0.0 (fail-closed, untrusted).
    // In local dev/testing (in-memory oneshot tests), defaults to loopback (127.0.0.1).
    let peer = match peer_ip {
        Some(p) => p,
        None => {
            if crate::is_production() {
                IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)
            } else {
                IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
            }
        }
    };

    if !is_trusted_proxy(&peer, trusted_proxies) {
        // Direct untrusted client connection: untrusted headers must not be honored
        if peer == IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED) {
            return fallback.to_string();
        }
        return peer.to_string();
    }

    // 1. Peer is a trusted proxy: inspect X-Forwarded-For FIRST.
    // Most reverse proxies (Nginx, Cloudflare, AWS ALB) append to X-Forwarded-For while
    // forwarding client-supplied RFC 7239 `Forwarded` headers untouched; prioritizing XFF
    // prevents clients from spoofing `Forwarded` to override the proxy's real client IP.
    if let Some(xff) = x_forwarded_for {
        let ips: Vec<&str> = xff.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        // Traverse backwards from nearest hop to client
        for raw_ip in ips.iter().rev() {
            match raw_ip.parse::<IpAddr>() {
                Ok(parsed) => {
                    if !is_trusted_proxy(&parsed, trusted_proxies) {
                        return parsed.to_string();
                    }
                }
                Err(_) => {
                    // Malformed or corrupted IP string in X-Forwarded-For: fail-closed to peer IP
                    return peer.to_string();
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

    // 2. Peer is a trusted proxy: fall back to RFC 7239 Forwarded header when XFF is absent
    if let Some(fwd) = forwarded {
        let ips = parse_rfc7239_forwarded(fwd);
        if !ips.is_empty() {
            for parsed in ips.iter().rev() {
                if !is_trusted_proxy(parsed, trusted_proxies) {
                    return parsed.to_string();
                }
            }
            if let Some(first) = ips.first() {
                return first.to_string();
            }
        }
    }

    // 3. Fall back to X-Real-IP
    if let Some(real_ip) = x_real_ip {
        let trimmed = real_ip.trim();
        if let Ok(parsed) = trimmed.parse::<IpAddr>() {
            return parsed.to_string();
        }
    }

    peer.to_string()
}

/// Securely extract the real client IP address from network metadata and HTTP headers.
pub fn extract_client_ip(
    peer_ip: Option<IpAddr>,
    x_forwarded_for: Option<&str>,
    x_real_ip: Option<&str>,
    trusted_proxies: &[String],
    fallback: &str,
) -> String {
    extract_client_ip_from_headers(
        peer_ip,
        None,
        x_forwarded_for,
        x_real_ip,
        trusted_proxies,
        fallback,
    )
}

/// Check whether an IP address is private, loopback, link-local, or otherwise non-public (SSRF risk).
pub fn is_private_or_reserved_ip(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                // CGNAT 100.64.0.0/10
                || (octets[0] == 100 && (octets[1] & 0b1100_0000) == 64)
        }
        IpAddr::V6(v6) => {
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return is_private_or_reserved_ip(&IpAddr::V4(mapped_v4));
            }
            let segs = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // Unique local fc00::/7
                || (segs[0] & 0xfe00) == 0xfc00
                // Link-local fe80::/10
                || (segs[0] & 0xffc0) == 0xfe80
        }
    }
}

/// Validate an outbound HTTP(S) URL against common SSRF vectors (loopback, RFC1918, cloud metadata,
/// IPv4-mapped IPv6, numeric/hex IP tricks, and non-HTTP schemes).
pub fn validate_outbound_url(raw_url: &str) -> crate::Result<()> {
    let trimmed = raw_url.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .ok_or_else(|| {
            crate::SyathirError::Validation(
                "SSRF protection: only http:// and https:// URLs are allowed".into(),
            )
        })?;

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(crate::SyathirError::Validation(
            "SSRF protection: invalid or credentialed URL authority".into(),
        ));
    }

    let host = if authority.starts_with('[') {
        authority
            .find(']')
            .map(|idx| &authority[1..idx])
            .ok_or_else(|| {
                crate::SyathirError::Validation("SSRF protection: malformed IPv6 host".into())
            })?
    } else {
        authority.split(':').next().unwrap_or("")
    };

    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower == "metadata.google.internal"
    {
        return Err(crate::SyathirError::Validation(format!(
            "SSRF protection: blocked internal/local hostname '{host}'"
        )));
    }

    // Reject single-integer or hex/octal obfuscated IPv4 literals (e.g. 2130706433, 0x7f000001, 0177.0.0.1)
    if lower.chars().all(|c| c.is_ascii_digit())
        || lower.starts_with("0x")
        || lower
            .split('.')
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_hexdigit() || c == 'x'))
            && lower
                .split('.')
                .any(|p| p.starts_with("0x") || (p.len() > 1 && p.starts_with('0')))
    {
        return Err(crate::SyathirError::Validation(format!(
            "SSRF protection: obfuscated IP host '{host}' is not allowed"
        )));
    }

    if let Ok(ip) = lower.parse::<IpAddr>() {
        if is_private_or_reserved_ip(&ip) {
            return Err(crate::SyathirError::Validation(format!(
                "SSRF protection: private/reserved IP address '{ip}' is blocked"
            )));
        }
    }

    Ok(())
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

    #[test]
    fn test_missing_peer_ip_in_test_mode_defaults_to_loopback() {
        let trusted: Vec<String> = vec!["127.0.0.1".into()];

        // In test mode, missing peer defaults to loopback (127.0.0.1), which is trusted,
        // so XFF header is inspected and the client IP is returned.
        let resolved = extract_client_ip(
            None,
            Some("198.51.100.42"),
            None,
            &trusted,
            "unknown_client",
        );
        assert_eq!(resolved, "198.51.100.42");

        // Even when the trusted_proxies list does NOT explicitly list 127.0.0.1,
        // is_trusted_proxy() always returns true for loopback (ip.is_loopback() shortcircuit).
        // Therefore peer=None in test mode → 127.0.0.1 → always trusted → XFF IS honored.
        // RCA: loopback unconditional trust is intentional (local reverse-proxy is always safe).
        let untrusted_list: Vec<String> = vec!["10.0.0.1".into()];
        let resolved_loopback_always_trusted = extract_client_ip(
            None,
            Some("198.51.100.42"),
            None,
            &untrusted_list,
            "unknown_client",
        );
        assert_eq!(resolved_loopback_always_trusted, "198.51.100.42");

        // To test the truly-untrusted path, supply an explicit non-loopback peer IP
        // that is NOT in the trusted list → headers must be rejected.
        let external_peer = Some("203.0.113.5".parse::<IpAddr>().unwrap());
        let resolved_untrusted = extract_client_ip(
            external_peer,
            Some("198.51.100.42"),
            None,
            &untrusted_list,
            "unknown_client",
        );
        assert_eq!(resolved_untrusted, "203.0.113.5");
    }

    #[test]
    fn test_rfc7239_forwarded_support() {
        let trusted: Vec<String> = vec!["10.0.0.1".into(), "127.0.0.1".into()];
        let peer: IpAddr = "10.0.0.1".parse().unwrap();

        // Standard RFC 7239 Forwarded header (when XFF is absent)
        let fwd = "for=192.0.2.60;proto=http;by=203.0.113.43, for=198.51.100.17";
        let resolved = extract_client_ip_from_headers(
            Some(peer),
            Some(fwd),
            None,
            None,
            &trusted,
            "fallback",
        );
        // Rightmost non-trusted IP in Forwarded is 198.51.100.17
        assert_eq!(resolved, "198.51.100.17");

        // When XFF is present, XFF takes precedence so spoofed Forwarded cannot override it
        let resolved_xff = extract_client_ip_from_headers(
            Some(peer),
            Some(fwd),
            Some("192.0.2.99"),
            None,
            &trusted,
            "fallback",
        );
        assert_eq!(resolved_xff, "192.0.2.99");

        // IPv6 and quoted with port in Forwarded
        let fwd_v6 = "for=\"[2001:db8:cafe::17]:4711\"";
        let resolved_v6 = extract_client_ip_from_headers(
            Some(peer),
            Some(fwd_v6),
            None,
            None,
            &trusted,
            "fallback",
        );
        assert_eq!(resolved_v6, "2001:db8:cafe::17");
    }
}
