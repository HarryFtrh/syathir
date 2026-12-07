use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use syathir_core::{current_timestamp_ms, Result};
use crate::mail::{Mailable, Message};

pub trait Notifiable: Send + Sync {
    fn route_notification_for_mail(&self) -> Option<String>;
    fn route_notification_for_webhook(&self) -> Option<String> {
        None
    }
    fn key(&self) -> String;
}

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

    async fn to_custom(
        &self,
        _channel: &str,
        notifiable: &dyn Notifiable,
    ) -> Result<Option<Value>> {
        self.to_database(notifiable).await
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Channel {
    Mail,
    Database,
    Webhook,
    Custom(String),
}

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

pub struct RawMail(pub Message);

#[async_trait]
impl Mailable for RawMail {
    async fn envelope(&self) -> Result<Message> {
        Ok(self.0.clone())
    }
}
