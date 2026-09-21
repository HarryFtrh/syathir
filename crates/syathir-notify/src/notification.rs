use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use syathir_core::Result;
use syathir_mail::{Mailable, Message};

pub fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Who can receive notifications.
pub trait Notifiable: Send + Sync {
    fn route_notification_for_mail(&self) -> Option<String>;
    fn key(&self) -> String;
}

/// A notification that may fan out to channels.
#[async_trait]
pub trait Notification: Send + Sync {
    fn via(&self) -> Vec<Channel>;

    async fn to_mail(&self, notifiable: &dyn Notifiable) -> Result<Option<Message>> {
        let _ = notifiable;
        Ok(None)
    }

    async fn to_database(&self, notifiable: &dyn Notifiable) -> Result<Option<Value>> {
        let _ = notifiable;
        Ok(None)
    }
}

/// Delivery channels for notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Mail,
    Database,
}

/// Stored database notification row.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DatabaseNotification {
    pub id: String,
    pub notifiable_id: String,
    pub data: Value,
    pub read: bool,
    pub created_at: i64,
}

impl DatabaseNotification {
    pub fn new(notifiable_id: impl Into<String>, data: Value) -> Self {
        Self {
            id: format!("notif-{}", uuid::Uuid::new_v4()),
            notifiable_id: notifiable_id.into(),
            data,
            read: false,
            created_at: current_timestamp_ms() as i64,
        }
    }
}

/// Wrap a [`Message`] as a one-off mailable (used internally / apps).
pub struct RawMail(pub Message);

#[async_trait]
impl Mailable for RawMail {
    async fn envelope(&self) -> Result<Message> {
        Ok(self.0.clone())
    }
}
