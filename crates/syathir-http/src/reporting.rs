//! W3C Reporting API and Browser Violation Reports.
//!
//! Complies with the official [W3C Reporting API](https://www.w3.org/TR/reporting-1/) specification.
//! Modern web browsers transmit violation reports (CSP, COOP/COEP isolation, deprecations, crashes)
//! asynchronously to endpoints declared via the `Reporting-Endpoints` HTTP response header.

use axum::body::Bytes;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Standard W3C header declaring reporting endpoints for modern browsers.
pub const HEADER_REPORTING_ENDPOINTS: &str = "reporting-endpoints";

/// Standard media type for browser violation and diagnostic reports.
pub const REPORTS_JSON_MIME: &str = "application/reports+json";

/// A single W3C Reporting API diagnostic or violation report.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserReport {
    /// Type of report (e.g. `"csp-violation"`, `"coop"`, `"deprecation"`, `"crash"`).
    #[serde(rename = "type")]
    pub r#type: String,
    /// Age of the report in milliseconds since occurrence.
    pub age: u64,
    /// URL of the document that generated the report.
    pub url: String,
    /// User Agent of the reporting browser.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    /// Report-specific payload body.
    pub body: Value,
}

/// Standard HTTP handler for receiving W3C `application/reports+json` payloads.
///
/// Logs reports to tracing / Telescope and returns HTTP 204 No Content.
pub async fn browser_reports_handler(body: Bytes) -> Response {
    if let Ok(reports) = serde_json::from_slice::<Vec<BrowserReport>>(&body) {
        for report in &reports {
            tracing::warn!(
                report_type = %report.r#type,
                url = %report.url,
                age_ms = report.age,
                "W3C Browser Report received"
            );
        }
    } else if let Ok(single) = serde_json::from_slice::<BrowserReport>(&body) {
        tracing::warn!(
            report_type = %single.r#type,
            url = %single.url,
            age_ms = single.age,
            "W3C Browser Report received"
        );
    }

    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn test_browser_report_deserialization_and_handler() {
        let payload = json!([{
            "type": "csp-violation",
            "age": 120,
            "url": "https://example.com/checkout",
            "user_agent": "Mozilla/5.0",
            "body": {
                "blockedURL": "http://evil.com/leak.js",
                "disposition": "enforce",
                "documentURL": "https://example.com/checkout",
                "effectiveDirective": "script-src"
            }
        }]);

        let bytes = Bytes::from(serde_json::to_vec(&payload).unwrap());
        let res = browser_reports_handler(bytes).await;
        assert_eq!(res.status(), StatusCode::NO_CONTENT);
    }
}
