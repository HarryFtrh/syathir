use axum::http::{HeaderMap, StatusCode};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use sha1::Digest;

use super::WEBSOCKET_GUID;

pub fn compute_accept_key(sec_websocket_key: &str) -> String {
    let mut hasher = sha1::Sha1::new();
    hasher.update(sec_websocket_key.trim().as_bytes());
    hasher.update(WEBSOCKET_GUID);
    STANDARD.encode(hasher.finalize())
}

pub fn validate_handshake(headers: &HeaderMap) -> Result<String, StatusCode> {
    validate_handshake_with_origins(headers, &[])
}

fn request_is_https(headers: &HeaderMap) -> bool {
    if let Some(proto) = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
    {
        if let Some(first) = proto.split(',').next() {
            if first.trim().eq_ignore_ascii_case("https") {
                return true;
            }
        }
    }
    if let Some(forwarded) = headers.get("forwarded").and_then(|v| v.to_str().ok()) {
        for part in forwarded.split([',', ';']) {
            if let Some((k, v)) = part.trim().split_once('=') {
                if k.trim().eq_ignore_ascii_case("proto")
                    && v.trim().trim_matches('"').eq_ignore_ascii_case("https")
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Validate WebSocket `Origin` header against an optional allowlist (or default CSWSH same-host guard).
pub fn validate_origin_with_allowlist(
    headers: &HeaderMap,
    allowed_origins: &[String],
) -> Result<(), StatusCode> {
    if !allowed_origins.is_empty() && !allowed_origins.iter().any(|allowed| allowed == "*") {
        let origin = headers
            .get("origin")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                tracing::warn!("Rejected WebSocket handshake: missing Origin header");
                StatusCode::FORBIDDEN
            })?;
        let matched = allowed_origins
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(origin.trim()));
        if !matched {
            tracing::warn!(origin = %origin, "Rejected WebSocket handshake: origin not in allowed list");
            return Err(StatusCode::FORBIDDEN);
        }
    } else if allowed_origins.is_empty() {
        // Default CSWSH guard: if a browser sends an `Origin` header, enforce same-host match
        // against the `Host` header when no explicit allowlist was configured.
        if let Some(raw_origin) = headers.get("origin") {
            let Ok(origin_str) = raw_origin.to_str() else {
                tracing::warn!("Rejected WebSocket handshake: non-UTF8 Origin header");
                return Err(StatusCode::FORBIDDEN);
            };
            let origin = origin_str.trim();
            if origin.is_empty() {
                return Err(StatusCode::FORBIDDEN);
            }
            let origin_lower = origin.to_ascii_lowercase();
            let after_scheme = if origin_lower.starts_with("https://") {
                &origin[8..]
            } else if origin_lower.starts_with("http://") {
                if request_is_https(headers) || syathir_core::is_production_like() {
                    tracing::warn!(origin = %origin, "Rejected WebSocket handshake: HTTP Origin on HTTPS/production request (scheme downgrade)");
                    return Err(StatusCode::FORBIDDEN);
                }
                &origin[7..]
            } else {
                tracing::warn!(origin = %origin, "Rejected WebSocket handshake: non-HTTP(S) Origin scheme");
                return Err(StatusCode::FORBIDDEN);
            };
            let origin_host = after_scheme.split('/').next().unwrap_or("");
            let host_matches = headers
                .get("host")
                .and_then(|v| v.to_str().ok())
                .map(|h| h.trim().eq_ignore_ascii_case(origin_host))
                .unwrap_or(false);
            if !host_matches {
                tracing::warn!(origin = %origin, "Rejected cross-origin WebSocket handshake (CSWSH guard)");
                return Err(StatusCode::FORBIDDEN);
            }
        }
    }
    Ok(())
}

pub fn validate_handshake_with_origins(
    headers: &HeaderMap,
    allowed_origins: &[String],
) -> Result<String, StatusCode> {
    validate_origin_with_allowlist(headers, allowed_origins)?;

    let connection = headers
        .get("connection")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_ascii_lowercase())
        .ok_or(StatusCode::BAD_REQUEST)?;

    if !connection.contains("upgrade") {
        return Err(StatusCode::BAD_REQUEST);
    }

    let upgrade = headers
        .get("upgrade")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_ascii_lowercase())
        .ok_or(StatusCode::BAD_REQUEST)?;

    if upgrade != "websocket" {
        return Err(StatusCode::BAD_REQUEST);
    }

    let version = headers
        .get("sec-websocket-version")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();

    if version != "13" {
        return Err(StatusCode::UPGRADE_REQUIRED);
    }

    let key = headers
        .get("sec-websocket-key")
        .and_then(|v| v.to_str().ok())
        .ok_or(StatusCode::BAD_REQUEST)?;

    Ok(compute_accept_key(key))
}
