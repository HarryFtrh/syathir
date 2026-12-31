use axum::body::Bytes;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const HEADER_REPORTING_ENDPOINTS: &str = "reporting-endpoints";

pub const REPORTS_JSON_MIME: &str = "application/reports+json";

/// Response or result type `BrowserReport` for reporting.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserReport {
    #[serde(rename = "type")]
    pub r#type: String,

    pub age: u64,

    pub url: String,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,

    pub body: Value,
}

fn sanitize_log_field(s: &str, max_len: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(max_len)
        .collect()
}

/// Optional callback sink extension for persisting or alerting on incoming W3C Browser Reports.
#[derive(Clone)]
pub struct BrowserReportSink(pub std::sync::Arc<dyn Fn(BrowserReport) + Send + Sync>);

impl BrowserReportSink {
    pub fn new<F>(f: F) -> Self
    where
        F: Fn(BrowserReport) + Send + Sync + 'static,
    {
        Self(std::sync::Arc::new(f))
    }
}

pub async fn browser_reports_handler(
    sink: Option<axum::Extension<BrowserReportSink>>,
    body: Bytes,
) -> Response {
    const MAX_REPORTS_PER_REQ: usize = 20;
    const MAX_FIELD_LEN: usize = 200;

    let reports: Vec<BrowserReport> =
        if let Ok(list) = serde_json::from_slice::<Vec<BrowserReport>>(&body) {
            list
        } else if let Ok(single) = serde_json::from_slice::<BrowserReport>(&body) {
            vec![single]
        } else {
            return StatusCode::BAD_REQUEST.into_response();
        };

    for report in reports.into_iter().take(MAX_REPORTS_PER_REQ) {
        let rtype = sanitize_log_field(&report.r#type, MAX_FIELD_LEN);
        let url = sanitize_log_field(&report.url, MAX_FIELD_LEN);
        let ua = report
            .user_agent
            .as_deref()
            .map(|s| sanitize_log_field(s, MAX_FIELD_LEN))
            .unwrap_or_default();
        let body_summary = sanitize_log_field(&report.body.to_string(), 512);
        tracing::warn!(
            report_type = %rtype,
            url = %url,
            user_agent = %ua,
            age_ms = report.age,
            body = %body_summary,
            "W3C Browser Report received"
        );
        if let Some(axum::Extension(ref s)) = sink {
            (s.0)(report);
        }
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
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let s = seen.clone();
        let sink = BrowserReportSink::new(move |rep| {
            assert_eq!(rep.r#type, "csp-violation");
            assert_eq!(rep.body["effectiveDirective"], "script-src");
            s.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        let res = browser_reports_handler(Some(axum::Extension(sink)), bytes).await;
        assert_eq!(res.status(), StatusCode::NO_CONTENT);
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 1);

        let bad = browser_reports_handler(None, Bytes::from_static(b"not-json")).await;
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    }
}
