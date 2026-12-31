use crate::mail::{Mailable, Message};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use syathir_core::{current_timestamp_ms, Result};

/// Trait defining `Notifiable` behavior for notification.
pub trait Notifiable: Send + Sync {
    fn route_notification_for_mail(&self) -> Option<String>;
    fn route_notification_for_webhook(&self) -> Option<String> {
        None
    }
    fn route_notification_for_broadcast(&self) -> Option<String> {
        Some(format!("private-user.{}", self.key()))
    }
    fn key(&self) -> String;
}

/// Trait defining `Notification` behavior for notification.
#[async_trait]
pub trait Notification: Send + Sync {
    fn via(&self) -> Vec<Channel>;

    fn should_send(&self, _notifiable: &dyn Notifiable, _channel: &Channel) -> bool {
        true
    }

    async fn to_mail(&self, notifiable: &dyn Notifiable) -> Result<Option<Message>> {
        let _ = notifiable;
        Ok(None)
    }

    async fn to_database(&self, notifiable: &dyn Notifiable) -> Result<Option<Value>> {
        let _ = notifiable;
        Ok(None)
    }

    async fn to_webhook(&self, notifiable: &dyn Notifiable) -> Result<Option<Value>> {
        let _ = notifiable;
        Ok(None)
    }

    async fn to_broadcast(&self, notifiable: &dyn Notifiable) -> Result<Option<Value>> {
        self.to_database(notifiable).await
    }

    async fn to_custom(
        &self,
        _channel: &str,
        notifiable: &dyn Notifiable,
    ) -> Result<Option<Value>> {
        self.to_database(notifiable).await
    }
}

/// Enumeration of `Channel` variants for notification.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Channel {
    Mail,
    Database,
    Webhook,
    Broadcast,
    Custom(String),
}

/// `DatabaseNotification` type for notification.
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
            created_at: current_timestamp_ms(),
        }
    }
}

/// `RawMail` type for notification.
pub struct RawMail(pub Message);

#[async_trait]
impl Mailable for RawMail {
    async fn envelope(&self) -> Result<Message> {
        Ok(self.0.clone())
    }
}
