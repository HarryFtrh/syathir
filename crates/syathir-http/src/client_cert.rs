//! IETF RFC 9440 — Client-Cert and Client-Cert-Chain HTTP Header Fields.
//!
//! Provides extractors, types, and helpers for standardized client certificate
//! forwarding from reverse proxies, API gateways, and service meshes (Envoy, Cloudflare, etc.).

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::StatusCode;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use syathir_core::{Result, SyathirError};

pub const HEADER_CLIENT_CERT: &str = "client-cert";
pub const HEADER_CLIENT_CERT_CHAIN: &str = "client-cert-chain";

/// Represents a validated client certificate forwarded via RFC 9440.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientCert {
    /// Raw DER-encoded certificate bytes.
    pub der_bytes: Vec<u8>,
}

impl ClientCert {
    /// Parse from RFC 9440 `Client-Cert` header value (e.g. `:MIIC/zCCAe...==:`).
    pub fn from_header_value(header: &str) -> Result<Self> {
        let trimmed = header.trim();
        let b64_str = if trimmed.starts_with(':') && trimmed.ends_with(':') && trimmed.len() >= 2 {
            &trimmed[1..trimmed.len() - 1]
        } else {
            // Some proxies might forward raw base64 without colons
            trimmed
        };

        let der_bytes = STANDARD
            .decode(b64_str)
            .map_err(|e| SyathirError::Validation(format!("Invalid RFC 9440 Client-Cert base64: {e}")))?;

        if der_bytes.len() < 4 || der_bytes[0] != 0x30 {
            return Err(SyathirError::Validation(
                "Invalid Client-Cert payload: expected ASN.1 DER X.509 SEQUENCE".into(),
            ));
        }

        Ok(Self { der_bytes })
    }

    /// Format to RFC 9440 `Client-Cert` structured byte sequence header value.
    pub fn to_header_value(&self) -> String {
        let b64 = STANDARD.encode(&self.der_bytes);
        format!(":{b64}:")
    }

    /// Convert DER bytes to PEM format.
    pub fn to_pem(&self) -> String {
        let b64 = STANDARD.encode(&self.der_bytes);
        let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
        for chunk in b64.as_bytes().chunks(64) {
            if let Ok(line) = std::str::from_utf8(chunk) {
                out.push_str(line);
                out.push('\n');
            }
        }
        out.push_str("-----END CERTIFICATE-----\n");
        out
    }
}

/// Check whether the immediate TCP peer is a trusted proxy allowed to forward `Client-Cert`.
///
/// Uses `ConnectInfo<SocketAddr>` from request extensions and validates against `TRUSTED_PROXIES`
/// (comma-separated CIDRs/IPs, defaulting to loopback). Fails closed in production if `ConnectInfo`
/// is missing.
fn is_peer_trusted_for_client_cert(parts: &Parts) -> bool {
    let peer_ip = parts
        .extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.ip());

    let peer = match peer_ip {
        Some(ip) => ip,
        None => {
            if syathir_core::is_production() {
                return false;
            }
            // In local/unit-test oneshot requests without a TCP socket, require explicit opt-in
            // or allow only non-production loopback testing.
            std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
        }
    };

    let trusted: Vec<String> = std::env::var("TRUSTED_PROXIES")
        .ok()
        .map(|v| {
            v.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_else(syathir_core::proxy::default_trusted_proxies);

    syathir_core::proxy::is_trusted_proxy(&peer, &trusted)
}

/// Axum extractor for RFC 9440 `Client-Cert`.
/// Returns 403 Forbidden if the immediate peer is not a trusted proxy,
/// 400 Bad Request if the header is malformed, or 401 Unauthorized if missing.
pub struct RequireClientCert(pub ClientCert);

impl<S> FromRequestParts<S> for RequireClientCert
where
    S: Send + Sync,
{
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> std::result::Result<Self, Self::Rejection> {
        if !is_peer_trusted_for_client_cert(parts) {
            return Err((
                StatusCode::FORBIDDEN,
                "RFC 9440 Client-Cert header is only accepted from a trusted proxy",
            ));
        }

        let Some(val) = parts.headers.get(HEADER_CLIENT_CERT) else {
            return Err((StatusCode::UNAUTHORIZED, "Missing RFC 9440 Client-Cert header"));
        };

        let Ok(s) = val.to_str() else {
            return Err((StatusCode::BAD_REQUEST, "Malformed Client-Cert header string"));
        };

        match ClientCert::from_header_value(s) {
            Ok(cert) => Ok(RequireClientCert(cert)),
            Err(_) => Err((StatusCode::BAD_REQUEST, "Invalid RFC 9440 Client-Cert byte sequence")),
        }
    }
}

/// Axum extractor for optional RFC 9440 `Client-Cert`.
/// Silently ignores `Client-Cert` headers arriving from untrusted peers.
pub struct MaybeClientCert(pub Option<ClientCert>);

impl<S> FromRequestParts<S> for MaybeClientCert
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> std::result::Result<Self, Self::Rejection> {
        if !is_peer_trusted_for_client_cert(parts) {
            return Ok(MaybeClientCert(None));
        }

        let Some(val) = parts.headers.get(HEADER_CLIENT_CERT) else {
            return Ok(MaybeClientCert(None));
        };

        if let Ok(s) = val.to_str() {
            if let Ok(cert) = ClientCert::from_header_value(s) {
                return Ok(MaybeClientCert(Some(cert)));
            }
        }

        Ok(MaybeClientCert(None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rfc9440_client_cert_roundtrip() {
        let mut fake_der = vec![0x30, 0x24];
        fake_der.extend_from_slice(b"DER-ENCODED-X509-CERT-PAYLOAD-SAMPLE");
        let cert = ClientCert {
            der_bytes: fake_der.clone(),
        };

        let hdr = cert.to_header_value();
        assert!(hdr.starts_with(':') && hdr.ends_with(':'));

        let parsed = ClientCert::from_header_value(&hdr).unwrap();
        assert_eq!(parsed.der_bytes, fake_der);

        let pem = parsed.to_pem();
        assert!(pem.starts_with("-----BEGIN CERTIFICATE-----\n"));
        assert!(pem.ends_with("-----END CERTIFICATE-----\n"));

        // Non-ASN.1 DER payloads must be rejected
        let bad_cert = ClientCert {
            der_bytes: b"NOT-A-DER-CERT".to_vec(),
        };
        assert!(ClientCert::from_header_value(&bad_cert.to_header_value()).is_err());
    }
}
