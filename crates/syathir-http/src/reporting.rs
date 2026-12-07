use axum::body::Bytes;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const HEADER_REPORTING_ENDPOINTS: &str = "reporting-endpoints";

pub const REPORTS_JSON_MIME: &str = "application/reports+json";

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

pub async fn browser_reports_handler(body: Bytes) -> Response {
    const MAX_REPORTS_PER_REQ: usize = 20;
    const MAX_FIELD_LEN: usize = 200;

    if let Ok(reports) = serde_json::from_slice::<Vec<BrowserReport>>(&body) {
        for report in reports.iter().take(MAX_REPORTS_PER_REQ) {
            let rtype = sanitize_log_field(&report.r#type, MAX_FIELD_LEN);
            let url = sanitize_log_field(&report.url, MAX_FIELD_LEN);
            tracing::warn!(
                report_type = %rtype,
                url = %url,
                age_ms = report.age,
                "W3C Browser Report received"
            );
        }
    } else if let Ok(single) = serde_json::from_slice::<BrowserReport>(&body) {
        let rtype = sanitize_log_field(&single.r#type, MAX_FIELD_LEN);
        let url = sanitize_log_field(&single.url, MAX_FIELD_LEN);
        tracing::warn!(
            report_type = %rtype,
            url = %url,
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
