use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::StatusCode;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use syathir_core::{Result, SyathirError};

pub const HEADER_CLIENT_CERT: &str = "client-cert";
pub const HEADER_CLIENT_CERT_CHAIN: &str = "client-cert-chain";

/// `ClientCert` type for client cert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientCert {
    pub der_bytes: Vec<u8>,
}

impl ClientCert {
    pub fn from_header_value(header: &str) -> Result<Self> {
        let trimmed = header.trim();
        let b64_str = if trimmed.starts_with(':') && trimmed.ends_with(':') && trimmed.len() >= 2 {
            &trimmed[1..trimmed.len() - 1]
        } else {
            trimmed
        };

        let der_bytes = STANDARD.decode(b64_str).map_err(|e| {
            SyathirError::Validation(format!("Invalid RFC 9440 Client-Cert base64: {e}"))
        })?;

        if der_bytes.len() < 4 || der_bytes[0] != 0x30 {
            return Err(SyathirError::Validation(
                "Invalid Client-Cert payload: expected ASN.1 DER X.509 SEQUENCE".into(),
            ));
        }
        // Validate outer ASN.1 DER SEQUENCE TLV length matches exact payload length.
        let len_byte = der_bytes[1];
        let (content_offset, content_len) = if len_byte & 0x80 == 0 {
            (2usize, len_byte as usize)
        } else {
            let num_len_bytes = (len_byte & 0x7F) as usize;
            if num_len_bytes == 0 || num_len_bytes > 4 || 2 + num_len_bytes > der_bytes.len() {
                return Err(SyathirError::Validation(
                    "Invalid Client-Cert ASN.1 DER length encoding".into(),
                ));
            }
            let mut n = 0usize;
            for &b in &der_bytes[2..2 + num_len_bytes] {
                n = (n << 8) | (b as usize);
            }
            (2 + num_len_bytes, n)
        };
        if content_offset.checked_add(content_len) != Some(der_bytes.len()) {
            return Err(SyathirError::Validation(
                "Invalid Client-Cert ASN.1 DER SEQUENCE length mismatch".into(),
            ));
        }

        Ok(Self { der_bytes })
    }

    pub fn to_header_value(&self) -> String {
        let b64 = STANDARD.encode(&self.der_bytes);
        format!(":{b64}:")
    }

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

fn is_peer_trusted_for_client_cert(parts: &Parts) -> bool {
    let peer_ip = parts
        .extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.ip());

    let peer = match peer_ip {
        Some(ip) => ip,
        None => {
            if syathir_core::is_production_like() {
                return false;
            }

            std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
        }
    };

    let trusted: Vec<String> = parts
        .extensions
        .get::<std::sync::Arc<syathir_core::AppState>>()
        .map_or_else(syathir_core::config::parse_trusted_proxies_from_env, |s| {
            s.app_config.server.trusted_proxies.clone()
        });

    syathir_core::proxy::is_trusted_proxy(&peer, &trusted)
}

/// `RequireClientCert` type for client cert.
pub struct RequireClientCert(pub ClientCert);

impl<S> FromRequestParts<S> for RequireClientCert
where
    S: Send + Sync,
{
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        if !is_peer_trusted_for_client_cert(parts) {
            return Err((
                StatusCode::FORBIDDEN,
                "RFC 9440 Client-Cert header is only accepted from a trusted proxy",
            ));
        }

        let Some(val) = parts.headers.get(HEADER_CLIENT_CERT) else {
            return Err((
                StatusCode::UNAUTHORIZED,
                "Missing RFC 9440 Client-Cert header",
            ));
        };

        let Ok(s) = val.to_str() else {
            return Err((
                StatusCode::BAD_REQUEST,
                "Malformed Client-Cert header string",
            ));
        };

        match ClientCert::from_header_value(s) {
            Ok(cert) => Ok(Self(cert)),
            Err(_) => Err((
                StatusCode::BAD_REQUEST,
                "Invalid RFC 9440 Client-Cert byte sequence",
            )),
        }
    }
}

/// `MaybeClientCert` type for client cert.
pub struct MaybeClientCert(pub Option<ClientCert>);

impl<S> FromRequestParts<S> for MaybeClientCert
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        if !is_peer_trusted_for_client_cert(parts) {
            return Ok(Self(None));
        }

        let Some(val) = parts.headers.get(HEADER_CLIENT_CERT) else {
            return Ok(Self(None));
        };

        if let Ok(s) = val.to_str() {
            if let Ok(cert) = ClientCert::from_header_value(s) {
                return Ok(Self(Some(cert)));
            }
        }

        Ok(Self(None))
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

        let bad_cert = ClientCert {
            der_bytes: b"NOT-A-DER-CERT".to_vec(),
        };
        assert!(ClientCert::from_header_value(&bad_cert.to_header_value()).is_err());
    }
}
