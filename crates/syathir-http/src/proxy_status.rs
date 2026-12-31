use std::fmt;

use axum::http::header::{HeaderName, HeaderValue};
use axum::response::Response;

pub const HEADER_PROXY_STATUS: &str = "proxy-status";

/// Error variants for proxy status error.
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

/// `ProxyStatus` type for proxy status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyStatus {
    pub proxy_name: String,

    pub error: Option<ProxyStatusError>,

    pub next_hop: Option<String>,

    pub details: Option<String>,
}

impl ProxyStatus {
    pub fn new(proxy_name: impl Into<String>) -> Self {
        Self {
            proxy_name: proxy_name.into(),
            error: None,
            next_hop: None,
            details: None,
        }
    }

    pub fn error(mut self, error: ProxyStatusError) -> Self {
        self.error = Some(error);
        self
    }

    pub fn next_hop(mut self, hop: impl Into<String>) -> Self {
        self.next_hop = Some(hop.into());
        self
    }

    pub fn details(mut self, details: impl Into<String>) -> Self {
        self.details = Some(details.into());
        self
    }

    pub fn to_header_value(&self) -> HeaderValue {
        HeaderValue::from_str(&self.to_string())
            .unwrap_or_else(|_| HeaderValue::from_static("proxy"))
    }
}

impl fmt::Display for ProxyStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.proxy_name)?;

        if let Some(ref err) = self.error {
            write!(f, "; error={err}")?;
        }
        if let Some(ref hop) = self.next_hop {
            let escaped = hop.replace('\\', "\\\\").replace('"', "\\\"");
            write!(f, "; next-hop=\"{escaped}\"")?;
        }
        if let Some(ref det) = self.details {
            let escaped = det.replace('\\', "\\\\").replace('"', "\\\"");
            write!(f, "; details=\"{escaped}\"")?;
        }

        Ok(())
    }
}

/// Trait defining `WithProxyStatus` behavior for proxy status.
pub trait WithProxyStatus {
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
            .next_hop("db-primary.internal:5432")
            .details("postgres pool connection timed out");

        let s = ps.to_string();
        assert_eq!(
            s,
            "syathir; error=connection_refused; next-hop=\"db-primary.internal:5432\"; details=\"postgres pool connection timed out\""
        );
    }

    #[test]
    fn test_proxy_status_escapes_quoted_strings() {
        let ps = ProxyStatus::new("syathir")
            .next_hop("edge\"1\\a")
            .details("timeout \"hard\" \\ retry");
        assert_eq!(
            ps.to_string(),
            "syathir; next-hop=\"edge\\\"1\\\\a\"; details=\"timeout \\\"hard\\\" \\\\ retry\""
        );
    }
}
