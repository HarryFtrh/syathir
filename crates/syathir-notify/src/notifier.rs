use std::collections::HashMap;
use std::sync::Arc;

use serde_json::json;
use syathir_core::{Result, SyathirError};
use syathir_mail::Mail;

#[cfg(feature = "database-channel")]
use crate::channels::SqlDatabaseChannel;
use crate::channels::{
    CustomChannel, DatabaseChannel, LogDatabase, LogWebhookChannel, WebhookChannel,
};
use crate::notification::{Channel, DatabaseNotification, Notifiable, Notification};

/// Dispatcher — `Notification::send(user, n)`.
#[derive(Clone)]
pub struct Notifier {
    mail: Option<Mail>,
    database: Option<Arc<dyn DatabaseChannel>>,
    webhook: Option<Arc<dyn WebhookChannel>>,
    custom_channels: HashMap<String, Arc<dyn CustomChannel>>,
}

impl Notifier {
    pub fn new() -> Self {
        Self {
            mail: Some(Mail::log()),
            database: Some(Arc::new(LogDatabase)),
            webhook: Some(Arc::new(LogWebhookChannel)),
            custom_channels: HashMap::new(),
        }
    }

    pub fn with_mail(mut self, mail: Mail) -> Self {
        self.mail = Some(mail);
        self
    }

    pub fn with_database(mut self, db: Arc<dyn DatabaseChannel>) -> Self {
        self.database = Some(db);
        self
    }

    #[cfg(feature = "database-channel")]
    pub fn with_sql_database(mut self, db: sea_orm::DatabaseConnection) -> Self {
        self.database = Some(Arc::new(SqlDatabaseChannel::new(db)));
        self
    }

    pub fn with_webhook(mut self, webhook: Arc<dyn WebhookChannel>) -> Self {
        self.webhook = Some(webhook);
        self
    }

    pub fn with_custom_channel(
        mut self,
        name: impl Into<String>,
        channel: Arc<dyn CustomChannel>,
    ) -> Self {
        self.custom_channels.insert(name.into(), channel);
        self
    }

    pub async fn send<N: Notification>(&self, notifiable: &dyn Notifiable, n: N) -> Result<()> {
        for channel in n.via() {
            match channel {
                Channel::Mail => {
                    if let Some(mail) = &self.mail {
                        if let Some(msg) = n.to_mail(notifiable).await? {
                            mail.raw(msg).await?;
                        }
                    }
                }
                Channel::Database => {
                    if let Some(db) = &self.database {
                        let data = n
                            .to_database(notifiable)
                            .await?
                            .unwrap_or_else(|| json!({}));
                        db.store(DatabaseNotification::new(notifiable.key(), data))
                            .await?;
                    }
                }
                Channel::Webhook => {
                    if let Some(webhook) = &self.webhook {
                        if let Some(payload) = n.to_webhook(notifiable).await? {
                            let url = notifiable
                                .route_notification_for_webhook()
                                .or_else(|| {
                                    payload
                                        .get("url")
                                        .and_then(|u| u.as_str())
                                        .map(ToString::to_string)
                                })
                                .ok_or_else(|| {
                                    SyathirError::Config(
                                        "No webhook URL configured on notifiable or notification payload".into(),
                                    )
                                })?;
                            webhook.send(&url, payload).await?;
                        }
                    }
                }
                Channel::Custom(name) => {
                    if let Some(custom_channel) = self.custom_channels.get(&name) {
                        let payload = n
                            .to_database(notifiable)
                            .await?
                            .unwrap_or_else(|| json!({}));
                        custom_channel.send(notifiable, payload).await?;
                    }
                }
            }
        }
        Ok(())
    }
}

impl Default for Notifier {
    fn default() -> Self {
        Self::new()
    }
}
