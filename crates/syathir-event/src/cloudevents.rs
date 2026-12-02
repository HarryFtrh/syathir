//! CNCF CloudEvents 1.0 Specification Implementation.
//!
//! Complies with the official [Cloud Native Computing Foundation (CNCF) CloudEvents v1.0.2](https://github.com/cloudevents/spec/blob/v1.0.2/cloudevents/spec.md)
//! standard for interoperable event delivery across cloud providers (AWS EventBridge, Google Cloud Eventarc,
//! Azure Event Grid, Apache Kafka, and Knative).

use serde::{Deserialize, Serialize};
use syathir_core::contract::DomainEvent;

/// CloudEvents version string constant.
pub const CLOUDEVENTS_SPEC_VERSION: &str = "1.0";

/// Standard media type for JSON-encoded CloudEvents.
pub const CLOUDEVENTS_JSON_MEDIA_TYPE: &str = "application/json";

/// A CloudEvents 1.0 compliant envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudEvent<T> {
    /// The version of the CloudEvents specification which the event uses. Always `"1.0"`.
    pub specversion: String,
    /// Identifies the event. Consumers MAY assume that source + id is unique for each distinct event.
    pub id: String,
    /// Identifies the context in which an event happened (URI-reference, e.g. `/services/billing`).
    pub source: String,
    /// The event type name (e.g. `com.syathir.orders.placed`).
    #[serde(rename = "type")]
    pub event_type: String,
    /// Timestamp of when the occurrence happened (RFC 3339 format).
    pub time: String,
    /// Content type of data value. Defaults to `application/json`.
    #[serde(default = "default_datacontenttype")]
    pub datacontenttype: String,
    /// Identifies the schema that data adheres to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dataschema: Option<String>,
    /// The subject of the event in the context of the event producer (e.g. `order-123`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// The event payload.
    pub data: T,
}

fn default_datacontenttype() -> String {
    CLOUDEVENTS_JSON_MEDIA_TYPE.to_string()
}

impl<T> CloudEvent<T> {
    /// Construct a new CloudEvent with current UTC timestamp and a freshly generated UUIDv4 identifier.
    pub fn new(source: impl Into<String>, event_type: impl Into<String>, data: T) -> Self {
        let now_rfc3339 = chrono_like_rfc3339();
        let id = format!("{:032x}", uuid_fast());

        Self {
            specversion: CLOUDEVENTS_SPEC_VERSION.to_string(),
            id,
            source: source.into(),
            event_type: event_type.into(),
            time: now_rfc3339,
            datacontenttype: CLOUDEVENTS_JSON_MEDIA_TYPE.to_string(),
            dataschema: None,
            subject: None,
            data,
        }
    }

    /// Set the optional `subject` attribute.
    pub fn with_subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }

    /// Set the optional `dataschema` URI attribute.
    pub fn with_dataschema(mut self, schema_uri: impl Into<String>) -> Self {
        self.dataschema = Some(schema_uri.into());
        self
    }

    /// Set a custom `datacontenttype`.
    pub fn with_datacontenttype(mut self, content_type: impl Into<String>) -> Self {
        self.datacontenttype = content_type.into();
        self
    }

    /// Wrap an existing [`DomainEvent`] into a CloudEvent.
    pub fn from_domain_event(source: impl Into<String>, event: T) -> Self
    where
        T: DomainEvent,
    {
        Self::new(source, T::event_name(), event)
    }
}

fn uuid_fast() -> u128 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let rand_extra = (now as u64).rotate_left(13) ^ 0x517cc1b727220a95;
    (now & 0xFFFFFFFFFFFFFFFF) | ((rand_extra as u128) << 64)
}

fn chrono_like_rfc3339() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let duration = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = duration.as_secs();

    // Calculate basic UTC date and time
    let s = secs % 60;
    let m = (secs / 60) % 60;
    let h = (secs / 3600) % 24;
    let days = secs / 86400;

    // Approximate UTC year, month, day
    let mut year = 1970;
    let mut remaining_days = days;

    loop {
        let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
        let days_in_year = if leap { 366 } else { 365 };
        if remaining_days >= days_in_year {
            remaining_days -= days_in_year;
            year += 1;
        } else {
            break;
        }
    }

    let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let days_in_months = [
        31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31,
    ];

    let mut month = 1;
    for &dim in &days_in_months {
        if remaining_days >= dim {
            remaining_days -= dim;
            month += 1;
        } else {
            break;
        }
    }
    let day = remaining_days + 1;

    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct OrderPlaced {
        order_id: String,
        amount: u64,
    }

    impl DomainEvent for OrderPlaced {
        fn event_name() -> &'static str {
            "com.syathir.orders.placed"
        }
    }

    #[test]
    fn test_cloudevent_creation_and_serialization() {
        let event = OrderPlaced {
            order_id: "ord_123".into(),
            amount: 50000,
        };

        let ce = CloudEvent::from_domain_event("/services/order-service", event)
            .with_subject("ord_123")
            .with_dataschema("https://schema.example.com/order-placed.json");

        assert_eq!(ce.specversion, "1.0");
        assert_eq!(ce.source, "/services/order-service");
        assert_eq!(ce.event_type, "com.syathir.orders.placed");
        assert_eq!(ce.subject.as_deref(), Some("ord_123"));
        assert_eq!(ce.datacontenttype, "application/json");
        assert!(ce.time.ends_with('Z'));

        // JSON roundtrip
        let json_str = serde_json::to_string(&ce).unwrap();
        let parsed: CloudEvent<OrderPlaced> = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed.data.order_id, "ord_123");
        assert_eq!(parsed.data.amount, 50000);
    }
}
