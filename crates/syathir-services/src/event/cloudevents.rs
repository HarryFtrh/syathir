use serde::{Deserialize, Serialize};
use syathir_core::contract::DomainEvent;

pub const CLOUDEVENTS_SPEC_VERSION: &str = "1.0";

pub const CLOUDEVENTS_JSON_MEDIA_TYPE: &str = "application/json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudEvent<T> {

    pub specversion: String,

    pub id: String,

    pub source: String,

    #[serde(rename = "type")]
    pub event_type: String,

    pub time: String,

    #[serde(default = "default_datacontenttype")]
    pub datacontenttype: String,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub dataschema: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,

    pub data: T,
}

fn default_datacontenttype() -> String {
    CLOUDEVENTS_JSON_MEDIA_TYPE.to_string()
}

impl<T> CloudEvent<T> {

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

    pub fn with_subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }

    pub fn with_dataschema(mut self, schema_uri: impl Into<String>) -> Self {
        self.dataschema = Some(schema_uri.into());
        self
    }

    pub fn with_datacontenttype(mut self, content_type: impl Into<String>) -> Self {
        self.datacontenttype = content_type.into();
        self
    }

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

    let s = secs % 60;
    let m = (secs / 60) % 60;
    let h = (secs / 3600) % 24;
    let days = secs / 86400;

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

        let json_str = serde_json::to_string(&ce).unwrap();
        let parsed: CloudEvent<OrderPlaced> = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed.data.order_id, "ord_123");
        assert_eq!(parsed.data.amount, 50000);
    }
}
