//! IETF RFC 9209 The `Proxy-Status` HTTP Response Header.
//!
//! Complies with the official [RFC 9209](https://www.rfc-editor.org/rfc/rfc9209.html) specification.
//! Provides standardized diagnostic information when reverse proxies, API gateways, or downstream
//! services encounter connectivity, DNS, TLS, or routing failures.

use std::fmt;

use axum::http::header::{HeaderName, HeaderValue};
use axum::response::Response;

/// Standard IETF RFC 9209 header name.
pub const HEADER_PROXY_STATUS: &str = "proxy-status";

/// Standardized RFC 9209 Proxy-Status error parameter types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyStatusError {
    DnsTimeout,
    DnsError,
    DestinationNotFound,
    DestinationUnavailable,
    DestinationIpProhibited,
    ConnectionRefused,
    ConnectionTerminated,
    ConnectionTimeout,
    ConnectionReadTimeout,
    TlsProtocolError,
    TlsCertificateError,
    HttpRequestError,
    HttpResponseError,
    ProxyInternalError,
}

impl ProxyStatusError {
    /// Return the exact IETF RFC 9209 string token.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::DnsTimeout => "dns_timeout",
            Self::DnsError => "dns_error",
            Self::DestinationNotFound => "destination_not_found",
            Self::DestinationUnavailable => "destination_unavailable",
            Self::DestinationIpProhibited => "destination_ip_prohibited",
            Self::ConnectionRefused => "connection_refused",
            Self::ConnectionTerminated => "connection_terminated",
            Self::ConnectionTimeout => "connection_timeout",
            Self::ConnectionReadTimeout => "connection_read_timeout",
            Self::TlsProtocolError => "tls_protocol_error",
            Self::TlsCertificateError => "tls_certificate_error",
            Self::HttpRequestError => "http_request_error",
            Self::HttpResponseError => "http_response_error",
            Self::ProxyInternalError => "proxy_internal_error",
        }
    }
}

impl fmt::Display for ProxyStatusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Structured representation of an RFC 9209 Proxy-Status header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyStatus {
    /// Identifier of the proxy or gateway emitting the header (e.g. `"syathir"`, `"api-gateway"`).
    pub proxy_name: String,
    /// Standardized error classification if a failure occurred.
    pub error: Option<ProxyStatusError>,
    /// Network address of the downstream next-hop.
    pub next_hop: Option<String>,
    /// Human-readable explanation.
    pub details: Option<String>,
}

impl ProxyStatus {
    /// Create a new ProxyStatus entry with the given gateway name.
    pub fn new(proxy_name: impl Into<String>) -> Self {
        Self {
            proxy_name: proxy_name.into(),
            error: None,
            next_hop: None,
            details: None,
        }
    }

    /// Set standard error classification.
    pub fn error(mut self, error: ProxyStatusError) -> Self {
        self.error = Some(error);
        self
    }

    /// Set downstream next-hop network address.
    pub fn next_hop(mut self, hop: impl Into<String>) -> Self {
        self.next_hop = Some(hop.into());
        self
    }

    /// Set diagnostic details string.
    pub fn details(mut self, details: impl Into<String>) -> Self {
        self.details = Some(details.into());
        self
    }

    /// Convert into standard Axum `HeaderValue`.
    pub fn to_header_value(&self) -> HeaderValue {
        HeaderValue::from_str(&self.to_string())
            .unwrap_or_else(|_| HeaderValue::from_static("syathir"))
    }
}

impl fmt::Display for ProxyStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.proxy_name)?;

        if let Some(ref err) = self.error {
            write!(f, "; error={err}")?;
        }
        if let Some(ref hop) = self.next_hop {
            write!(f, "; next-hop=\"{hop}\"")?;
        }
        if let Some(ref det) = self.details {
            write!(f, "; details=\"{det}\"")?;
        }

        Ok(())
    }
}

/// Extension trait for attaching RFC 9209 `Proxy-Status` headers to responses.
pub trait WithProxyStatus {
    /// Append an RFC 9209 `Proxy-Status` header.
    fn with_proxy_status(self, ps: ProxyStatus) -> Self;
}

impl WithProxyStatus for Response {
    fn with_proxy_status(mut self, ps: ProxyStatus) -> Self {
        self.headers_mut().insert(
            HeaderName::from_static("proxy-status"),
            ps.to_header_value(),
        );
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_proxy_status_formatting() {
        let ps = ProxyStatus::new("syathir")
            .error(ProxyStatusError::ConnectionRefused)
            .next_hop("10.0.0.5:5432")
            .details("postgres pool connection timed out");

        let s = ps.to_string();
        assert_eq!(
            s,
            "syathir; error=connection_refused; next-hop=\"10.0.0.5:5432\"; details=\"postgres pool connection timed out\""
        );
    }
}
