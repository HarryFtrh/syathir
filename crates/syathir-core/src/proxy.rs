use std::net::IpAddr;

pub const DEFAULT_TRUSTED_PROXIES: &[&str] = &["127.0.0.1", "::1"];

pub fn default_trusted_proxies() -> Vec<String> {
    DEFAULT_TRUSTED_PROXIES
        .iter()
        .map(std::string::ToString::to_string)
        .collect()
}

fn normalize_ip(ip: &IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(*ip, IpAddr::V4),
        IpAddr::V4(_) => *ip,
    }
}

pub fn cidr_matches(ip: &IpAddr, net: &IpAddr, bits: u8) -> bool {
    let ip_norm = normalize_ip(ip);
    match net {
        IpAddr::V4(net4) => {
            let IpAddr::V4(ip4) = ip_norm else {
                return false;
            };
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
            (u32::from(ip4) & mask) == (u32::from(*net4) & mask)
        }
        IpAddr::V6(net6) => {
            if bits > 128 {
                return false;
            }
            if let Some(net4) = net6.to_ipv4_mapped() {
                if bits >= 96 {
                    let IpAddr::V4(ip4) = ip_norm else {
                        return false;
                    };
                    let v4_bits = bits - 96;
                    if v4_bits == 0 {
                        return true;
                    }
                    let mask = if v4_bits == 32 {
                        u32::MAX
                    } else {
                        !((1u32 << (32 - v4_bits)) - 1)
                    };
                    return (u32::from(ip4) & mask) == (u32::from(net4) & mask);
                }
            }
            let IpAddr::V6(ip6) = ip_norm else {
                return false;
            };
            if bits == 0 {
                return true;
            }
            let mask = if bits == 128 {
                u128::MAX
            } else {
                !((1u128 << (128 - bits)) - 1)
            };
            (u128::from(ip6) & mask) == (u128::from(*net6) & mask)
        }
    }
}

pub fn is_trusted_proxy(ip: &IpAddr, trusted_list: &[String]) -> bool {
    let norm = normalize_ip(ip);
    let ip = &norm;
    if trusted_list.is_empty() && ip.is_loopback() {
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
        if pattern.eq_ignore_ascii_case("loopback") && ip.is_loopback() {
            return true;
        }
        if let Some((cidr_ip, mask_bits)) = pattern.split_once('/') {
            if let (Ok(net_ip), Ok(bits)) = (
                cidr_ip.trim().parse::<IpAddr>(),
                mask_bits.trim().parse::<u8>(),
            ) {
                if cidr_matches(ip, &net_ip, bits) {
                    return true;
                }
            }
        } else if let Ok(pat_ip) = pattern.parse::<IpAddr>() {
            if normalize_ip(&pat_ip) == *ip {
                return true;
            }
        }
    }
    false
}

pub fn parse_rfc7239_forwarded(forwarded: &str) -> Vec<IpAddr> {
    parse_rfc7239_forwarded_strict(forwarded).unwrap_or_default()
}

pub fn parse_rfc7239_forwarded_strict(forwarded: &str) -> Option<Vec<IpAddr>> {
    let mut ips = Vec::new();
    for element in forwarded.split(',') {
        for param in element.split(';') {
            let param = param.trim();
            if param
                .as_bytes()
                .get(..4)
                .is_some_and(|b| b.eq_ignore_ascii_case(b"for="))
            {
                let val = &param[4..];
                let unquoted = val.trim().trim_matches('"');
                let ip_str = if let Some(bracket_end) = unquoted.find(']') {
                    if unquoted.starts_with('[') {
                        &unquoted[1..bracket_end]
                    } else {
                        return None;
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
                match ip_str.parse::<IpAddr>() {
                    Ok(ip) => ips.push(ip),
                    Err(_) => return None,
                }
            }
        }
    }
    Some(ips)
}

pub fn extract_client_ip_from_headers(
    peer_ip: Option<IpAddr>,
    forwarded: Option<&str>,
    x_forwarded_for: Option<&str>,
    x_real_ip: Option<&str>,
    trusted_proxies: &[String],
    fallback: &str,
) -> String {
    extract_client_ip_with_cf(
        peer_ip,
        None,
        forwarded,
        x_forwarded_for,
        x_real_ip,
        trusted_proxies,
        fallback,
    )
}

/// Resolve the real client IP from reverse-proxy headers, honoring Cloudflare's
/// `CF-Connecting-IP` ONLY when the immediate peer matches `cf_trusted_proxies`.
///
/// Unlike [`extract_client_ip_with_cf`], this prevents clients behind non-Cloudflare
/// trusted proxies (e.g. Nginx/ALB that do not strip `CF-Connecting-IP`) from spoofing
/// their IP address.
#[allow(clippy::too_many_arguments)]
pub fn extract_client_ip_with_cf_proxies(
    peer_ip: Option<IpAddr>,
    cf_connecting_ip: Option<&str>,
    cf_trusted_proxies: &[String],
    forwarded: Option<&str>,
    x_forwarded_for: Option<&str>,
    x_real_ip: Option<&str>,
    trusted_proxies: &[String],
    fallback: &str,
) -> String {
    let peer = match peer_ip {
        Some(p) => p,
        None => {
            if crate::is_production_like() {
                IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)
            } else {
                IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
            }
        }
    };
    let cf_verified =
        if !cf_trusted_proxies.is_empty() && is_trusted_proxy(&peer, cf_trusted_proxies) {
            cf_connecting_ip
        } else {
            None
        };
    extract_client_ip_with_cf(
        peer_ip,
        cf_verified,
        forwarded,
        x_forwarded_for,
        x_real_ip,
        trusted_proxies,
        fallback,
    )
}

/// Resolve the real client IP from reverse-proxy headers, prioritizing Cloudflare's
/// `CF-Connecting-IP` when the immediate peer is inside `trusted_proxies`.
///
/// **Security note**: Only pass `Some(cf_connecting_ip)` when Cloudflare proxy trust has
/// been explicitly enabled or verified (prefer [`extract_client_ip_with_cf_proxies`] with
/// a dedicated Cloudflare CIDR allowlist). Untrusted peers can never spoof headers.
pub fn extract_client_ip_with_cf(
    peer_ip: Option<IpAddr>,
    cf_connecting_ip: Option<&str>,
    forwarded: Option<&str>,
    x_forwarded_for: Option<&str>,
    x_real_ip: Option<&str>,
    trusted_proxies: &[String],
    fallback: &str,
) -> String {
    let peer = match peer_ip {
        Some(p) => p,
        None => {
            if crate::is_production_like() {
                IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)
            } else {
                IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
            }
        }
    };

    if !is_trusted_proxy(&peer, trusted_proxies) {
        if peer == IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED) {
            return fallback.to_string();
        }
        return peer.to_string();
    }

    if let Some(cf_ip) = cf_connecting_ip {
        let trimmed = cf_ip.trim();
        if let Ok(parsed) = trimmed.parse::<IpAddr>() {
            return parsed.to_string();
        }
    }

    if let Some(xff) = x_forwarded_for {
        let ips: Vec<&str> = xff
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();

        for raw_ip in ips.iter().rev() {
            match raw_ip.parse::<IpAddr>() {
                Ok(parsed) => {
                    if !is_trusted_proxy(&parsed, trusted_proxies) {
                        return parsed.to_string();
                    }
                }
                Err(_) => {
                    return peer.to_string();
                }
            }
        }

        if let Some(first) = ips.first() {
            if let Ok(parsed) = first.parse::<IpAddr>() {
                return parsed.to_string();
            }
        }
        return peer.to_string();
    }

    if let Some(fwd) = forwarded {
        match parse_rfc7239_forwarded_strict(fwd) {
            Some(ips) if !ips.is_empty() => {
                for parsed in ips.iter().rev() {
                    if !is_trusted_proxy(parsed, trusted_proxies) {
                        return parsed.to_string();
                    }
                }
                if let Some(first) = ips.first() {
                    return first.to_string();
                }
            }
            None => {
                return peer.to_string();
            }
            _ => {}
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

pub fn is_private_or_reserved_ip(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();

            octets[0] == 0
                || octets[0] >= 240
                || v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || (octets[0] == 100 && (octets[1] & 0b1100_0000) == 64)
                || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
                || (octets[0] == 192 && octets[1] == 0 && octets[2] == 2)
                || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19))
                || (octets[0] == 198 && octets[1] == 51 && octets[2] == 100)
                || (octets[0] == 203 && octets[1] == 0 && octets[2] == 113)
        }
        IpAddr::V6(v6) => {
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return is_private_or_reserved_ip(&IpAddr::V4(mapped_v4));
            }
            let segs = v6.segments();

            let is_v4_compat = segs[0] == 0
                && segs[1] == 0
                && segs[2] == 0
                && segs[3] == 0
                && segs[4] == 0
                && segs[5] == 0;
            let is_nat64 = segs[0] == 0x0064
                && segs[1] == 0xff9b
                && segs[2] == 0
                && segs[3] == 0
                && segs[4] == 0
                && segs[5] == 0;
            if is_v4_compat || is_nat64 {
                let embedded_v4 = std::net::Ipv4Addr::new(
                    (segs[6] >> 8) as u8,
                    (segs[6] & 0xff) as u8,
                    (segs[7] >> 8) as u8,
                    (segs[7] & 0xff) as u8,
                );
                if is_private_or_reserved_ip(&IpAddr::V4(embedded_v4)) {
                    return true;
                }
            }
            // 6to4 (2002::/16) embeds an IPv4 address in segments 1 and 2
            if segs[0] == 0x2002 {
                let embedded_v4 = std::net::Ipv4Addr::new(
                    (segs[1] >> 8) as u8,
                    (segs[1] & 0xff) as u8,
                    (segs[2] >> 8) as u8,
                    (segs[2] & 0xff) as u8,
                );
                if is_private_or_reserved_ip(&IpAddr::V4(embedded_v4)) {
                    return true;
                }
            }
            // RFC 2765 / RFC 6052 SIIT IPv4-translated prefix (::ffff:0:0/96),
            // RFC 8215 local-use NAT64 (64:ff9b:1::/48), Teredo (2001::/32),
            // and RFC 5180 benchmarking (2001:2::/48)
            let is_siit = segs[0] == 0
                && segs[1] == 0
                && segs[2] == 0
                && segs[3] == 0
                && segs[4] == 0xffff
                && segs[5] == 0;
            let is_local_nat64 = segs[0] == 0x0064 && segs[1] == 0xff9b && segs[2] == 0x0001;
            let is_teredo = segs[0] == 0x2001 && segs[1] == 0x0000;
            let is_benchmarking = segs[0] == 0x2001 && segs[1] == 0x0002 && segs[2] == 0x0000;
            if is_siit || is_local_nat64 || is_teredo || is_benchmarking {
                return true;
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segs[0] & 0xfe00) == 0xfc00
                || (segs[0] & 0xffc0) == 0xfe80
                || (segs[0] & 0xffc0) == 0xfec0
                || (segs[0] == 0x2001 && segs[1] == 0x0db8)
                || (segs[0] == 0x0100 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0)
        }
    }
}

pub fn parse_and_validate_outbound_host(raw_url: &str) -> crate::Result<(String, u16)> {
    let trimmed = raw_url.trim();
    if trimmed.contains('\\') || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(crate::SyathirError::Validation(
            "SSRF protection: URL contains illegal backslash or control characters".into(),
        ));
    }
    let (default_port, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (443u16, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (80u16, r)
    } else {
        return Err(crate::SyathirError::Validation(
            "SSRF protection: only http:// and https:// URLs are allowed".into(),
        ));
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(crate::SyathirError::Validation(
            "SSRF protection: invalid or credentialed URL authority".into(),
        ));
    }

    let (host, port) = if authority.starts_with('[') {
        let bracket_end = authority.find(']').ok_or_else(|| {
            crate::SyathirError::Validation("SSRF protection: malformed IPv6 host".into())
        })?;
        let h = &authority[1..bracket_end];
        let after = &authority[bracket_end + 1..];
        let p = if after.is_empty() {
            default_port
        } else if let Some(p_str) = after.strip_prefix(':') {
            p_str.parse::<u16>().map_err(|_| {
                crate::SyathirError::Validation("SSRF protection: invalid port".into())
            })?
        } else {
            return Err(crate::SyathirError::Validation(
                "SSRF protection: malformed IPv6 authority".into(),
            ));
        };
        (h, p)
    } else if let Some((h, p_str)) = authority.rsplit_once(':') {
        let p = p_str
            .parse::<u16>()
            .map_err(|_| crate::SyathirError::Validation("SSRF protection: invalid port".into()))?;
        (h, p)
    } else {
        (authority, default_port)
    };

    if !host.is_ascii() {
        return Err(crate::SyathirError::Validation(
            "SSRF protection: non-ASCII / IDNA hostnames must be punycode-encoded ASCII".into(),
        ));
    }

    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty()
        || lower.contains('%')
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

    let parts: Vec<&str> = lower.split('.').collect();
    let all_numeric_like = !parts.is_empty()
        && parts.iter().all(|p| {
            !p.is_empty()
                && (p.chars().all(|c| c.is_ascii_digit())
                    || (p.starts_with("0x")
                        && p.len() > 2
                        && p[2..].chars().all(|c| c.is_ascii_hexdigit())))
        });
    if all_numeric_like {
        let canonical = parts.len() == 4
            && parts.iter().all(|p| {
                p.chars().all(|c| c.is_ascii_digit()) && (p.len() == 1 || !p.starts_with('0'))
            });
        if !canonical {
            return Err(crate::SyathirError::Validation(format!(
                "SSRF protection: non-canonical/short/obfuscated IP host '{host}' is not allowed"
            )));
        }
    }

    if let Ok(ip) = lower.parse::<IpAddr>() {
        if is_private_or_reserved_ip(&ip) {
            return Err(crate::SyathirError::Validation(format!(
                "SSRF protection: private/reserved IP address '{ip}' is blocked"
            )));
        }
    }

    Ok((lower, port))
}

pub fn validate_outbound_url(raw_url: &str) -> crate::Result<()> {
    let _ = parse_and_validate_outbound_host(raw_url)?;
    Ok(())
}

pub async fn validate_outbound_url_async(raw_url: &str) -> crate::Result<()> {
    let (host, port) = parse_and_validate_outbound_host(raw_url)?;

    if host.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    let addrs = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|e| {
            crate::SyathirError::Validation(format!(
                "SSRF protection: DNS resolution failed for '{host}': {e}"
            ))
        })?;
    let mut resolved_any = false;
    for sock in addrs {
        resolved_any = true;
        if is_private_or_reserved_ip(&sock.ip()) {
            return Err(crate::SyathirError::Validation(format!(
                "SSRF protection: host '{host}' resolved to private/reserved IP '{}'",
                sock.ip()
            )));
        }
    }
    if !resolved_any {
        return Err(crate::SyathirError::Validation(format!(
            "SSRF protection: host '{host}' did not resolve to any IP address"
        )));
    }
    Ok(())
}

pub async fn resolve_safe_host(host: &str) -> std::io::Result<Vec<std::net::SocketAddr>> {
    let addrs = tokio::net::lookup_host((host, 0)).await?;
    let mut safe = Vec::new();
    for sock in addrs {
        if is_private_or_reserved_ip(&sock.ip()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "SSRF protection: host '{host}' resolved to private/reserved IP '{}'",
                    sock.ip()
                ),
            ));
        }
        safe.push(sock);
    }
    if safe.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            format!("SSRF protection: host '{host}' resolved to no addresses"),
        ));
    }
    Ok(safe)
}

/// Redact userinfo credentials (`user:pass@`) from a URL while keeping query `@` parameters intact.
pub fn redact_url_credentials_with(url: &str, replacement: &str) -> String {
    let trimmed = url.trim();
    if let Some(scheme_end) = trimmed.find("://") {
        let after_scheme = &trimmed[scheme_end + 3..];
        let authority_end = after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..authority_end];
        if let Some(at_pos) = authority.rfind('@') {
            let prefix = &trimmed[..scheme_end + 3];
            let rest = &after_scheme[at_pos + 1..];
            return format!("{prefix}{replacement}@{rest}");
        }
    }
    trimmed.to_string()
}

/// Redact userinfo credentials (`user:pass@`) from a URL with `"***"`.
pub fn redact_url_credentials(url: &str) -> String {
    redact_url_credentials_with(url, "***")
}

pub fn constant_time_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

pub fn extract_bearer_token(auth_header: &str) -> Option<&str> {
    auth_header
        .strip_prefix("Bearer ")
        .or_else(|| auth_header.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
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
        let net = "192.0.2.0".parse::<IpAddr>().unwrap();
        let ip_inside = "192.0.2.42".parse::<IpAddr>().unwrap();
        let ip_outside = "198.51.100.1".parse::<IpAddr>().unwrap();

        assert!(cidr_matches(&ip_inside, &net, 24));
        assert!(!cidr_matches(&ip_outside, &net, 24));

        let net_c = "203.0.113.0".parse::<IpAddr>().unwrap();
        let ip_c = "203.0.113.55".parse::<IpAddr>().unwrap();
        assert!(cidr_matches(&ip_c, &net_c, 24));
    }

    #[test]
    fn test_untrusted_peer_spoofing_rejected() {
        let peer: IpAddr = "203.0.113.195".parse().unwrap();
        let trusted: Vec<String> = vec!["127.0.0.1".into()];

        let resolved = extract_client_ip_from_headers(
            Some(peer),
            None,
            Some("192.0.2.1, 198.51.100.8"),
            Some("192.0.2.1"),
            &trusted,
            "fallback",
        );

        assert_eq!(resolved, "203.0.113.195");
    }

    #[test]
    fn test_trusted_peer_header_honored() {
        let peer: IpAddr = "127.0.0.1".parse().unwrap();
        let trusted: Vec<String> = vec!["127.0.0.1".into()];

        let resolved = extract_client_ip_from_headers(
            Some(peer),
            None,
            Some("198.51.100.42, 192.0.2.1"),
            None,
            &trusted,
            "fallback",
        );

        assert_eq!(resolved, "192.0.2.1");
    }

    #[test]
    fn test_missing_peer_ip_in_test_mode_defaults_to_loopback() {
        let trusted: Vec<String> = vec!["127.0.0.1".into()];

        let resolved = extract_client_ip_from_headers(
            None,
            None,
            Some("198.51.100.42"),
            None,
            &trusted,
            "unknown_client",
        );
        assert_eq!(resolved, "198.51.100.42");

        let resolved_trusted_loopback = extract_client_ip_from_headers(
            Some("127.0.0.1".parse().unwrap()),
            None,
            Some("198.51.100.42"),
            None,
            &trusted,
            "unknown_client",
        );
        assert_eq!(resolved_trusted_loopback, "198.51.100.42");

        let untrusted_list: Vec<String> = vec!["192.0.2.1".into()];
        let resolved_excluded_loopback = extract_client_ip_from_headers(
            None,
            None,
            Some("198.51.100.42"),
            None,
            &untrusted_list,
            "unknown_client",
        );
        assert_eq!(resolved_excluded_loopback, "127.0.0.1");

        let external_peer = Some("203.0.113.5".parse::<IpAddr>().unwrap());
        let resolved_untrusted = extract_client_ip_from_headers(
            external_peer,
            None,
            Some("198.51.100.42"),
            None,
            &untrusted_list,
            "unknown_client",
        );
        assert_eq!(resolved_untrusted, "203.0.113.5");
    }

    #[test]
    fn test_rfc7239_forwarded_support() {
        let trusted: Vec<String> = vec!["192.0.2.1".into(), "127.0.0.1".into()];
        let peer: IpAddr = "192.0.2.1".parse().unwrap();

        let fwd = "for=192.0.2.60;proto=http;by=203.0.113.43, for=198.51.100.17";
        let resolved =
            extract_client_ip_from_headers(Some(peer), Some(fwd), None, None, &trusted, "fallback");

        assert_eq!(resolved, "198.51.100.17");

        let resolved_xff = extract_client_ip_from_headers(
            Some(peer),
            Some(fwd),
            Some("192.0.2.99"),
            None,
            &trusted,
            "fallback",
        );
        assert_eq!(resolved_xff, "192.0.2.99");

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

    #[test]
    fn test_ipv4_mapped_ipv6_trusted_proxy() {
        let mapped_loopback: IpAddr = "::ffff:127.0.0.1".parse().unwrap();
        assert!(is_trusted_proxy(
            &mapped_loopback,
            &["127.0.0.1".to_string()]
        ));
        assert!(is_trusted_proxy(
            &mapped_loopback,
            &["127.0.0.0/8".to_string()]
        ));
        let mapped_private: IpAddr = "::ffff:10.0.0.5".parse().unwrap();
        assert!(is_trusted_proxy(
            &mapped_private,
            &["10.0.0.0/8".to_string()]
        ));
        assert!(!is_trusted_proxy(
            &mapped_private,
            &["127.0.0.1".to_string()]
        ));
    }

    #[test]
    fn test_non_canonical_ipv6_and_ipv4_mapped_trusted_proxy_patterns() {
        let ipv4_peer: IpAddr = "10.0.0.1".parse().unwrap();
        assert!(is_trusted_proxy(
            &ipv4_peer,
            &["::ffff:10.0.0.1".to_string()]
        ));

        let mapped_peer: IpAddr = "::ffff:10.0.0.1".parse().unwrap();
        assert!(is_trusted_proxy(&mapped_peer, &["10.0.0.1".to_string()]));

        let ipv6_peer: IpAddr = "2001:db8::1".parse().unwrap();
        assert!(is_trusted_proxy(&ipv6_peer, &["2001:0db8::1".to_string()]));
        assert!(is_trusted_proxy(&ipv6_peer, &["2001:DB8::1".to_string()]));
        assert!(!is_trusted_proxy(&ipv6_peer, &["2001:0db8::2".to_string()]));
    }

    #[test]
    fn test_siit_ipv6_prefix_blocked_as_reserved() {
        let siit_loopback: IpAddr = "::ffff:0:127.0.0.1".parse().unwrap();
        let siit_public: IpAddr = "::ffff:0:8.8.8.8".parse().unwrap();
        assert!(is_private_or_reserved_ip(&siit_loopback));
        assert!(is_private_or_reserved_ip(&siit_public));
    }

    #[test]
    fn test_empty_or_invalid_xff_does_not_fallback_to_x_real_ip() {
        let peer: IpAddr = "127.0.0.1".parse().unwrap();
        let trusted: Vec<String> = vec!["127.0.0.1".into()];

        let empty_xff = extract_client_ip_from_headers(
            Some(peer),
            None,
            Some(""),
            Some("198.51.100.99"),
            &trusted,
            "fallback",
        );
        assert_eq!(empty_xff, "127.0.0.1");

        let blank_xff = extract_client_ip_from_headers(
            Some(peer),
            None,
            Some(" ,  "),
            Some("198.51.100.99"),
            &trusted,
            "fallback",
        );
        assert_eq!(blank_xff, "127.0.0.1");

        let invalid_xff = extract_client_ip_from_headers(
            Some(peer),
            None,
            Some("not-an-ip"),
            Some("198.51.100.99"),
            &trusted,
            "fallback",
        );
        assert_eq!(invalid_xff, "127.0.0.1");
    }

    #[test]
    fn extract_client_ip_with_cf_trusts_only_trusted_proxies() {
        let trusted = vec!["127.0.0.1".to_string(), "172.18.0.0/16".to_string()];
        let trusted_peer: IpAddr = "172.18.0.5".parse().unwrap();
        let untrusted_peer: IpAddr = "203.0.113.50".parse().unwrap();

        // Trusted peer -> CF-Connecting-IP wins over XFF / X-Real-IP
        let cf_resolved = extract_client_ip_with_cf(
            Some(trusted_peer),
            Some("198.51.100.77"),
            None,
            Some("198.51.100.10"),
            Some("198.51.100.20"),
            &trusted,
            "fallback",
        );
        assert_eq!(cf_resolved, "198.51.100.77");

        // Untrusted peer -> cannot spoof CF-Connecting-IP
        let spoofed = extract_client_ip_with_cf(
            Some(untrusted_peer),
            Some("1.2.3.4"),
            None,
            Some("5.6.7.8"),
            Some("9.10.11.12"),
            &trusted,
            "fallback",
        );
        assert_eq!(spoofed, "203.0.113.50");

        // Invalid CF-Connecting-IP falls back to XFF
        let invalid_cf = extract_client_ip_with_cf(
            Some(trusted_peer),
            Some("not-a-valid-ip"),
            None,
            Some("198.51.100.10"),
            None,
            &trusted,
            "fallback",
        );
        assert_eq!(invalid_cf, "198.51.100.10");
    }

    #[test]
    fn cidr_matches_handles_ipv4_mapped_ipv6_masks_accurately() {
        let mapped_ip: IpAddr = "::ffff:10.0.0.5".parse().unwrap();
        let plain_ip: IpAddr = "10.0.0.5".parse().unwrap();
        let other_ip: IpAddr = "10.1.0.5".parse().unwrap();

        assert!(is_trusted_proxy(
            &mapped_ip,
            &["::ffff:10.0.0.0/104".to_string()]
        ));
        assert!(is_trusted_proxy(
            &plain_ip,
            &["::ffff:10.0.0.0/104".to_string()]
        ));
        assert!(!is_trusted_proxy(
            &other_ip,
            &["::ffff:10.0.0.0/120".to_string()]
        ));
        assert!(is_trusted_proxy(
            &plain_ip,
            &["::ffff:10.0.0.5/128".to_string()]
        ));
        assert!(is_trusted_proxy(
            &plain_ip,
            &["::ffff:0.0.0.0/96".to_string()]
        ));
        // A prefix < 96 on an IPv4-mapped IPv6 literal must NOT be truncated into an IPv4 /24.
        assert!(!is_trusted_proxy(
            &plain_ip,
            &["::ffff:10.0.0.0/24".to_string()]
        ));
    }
}
