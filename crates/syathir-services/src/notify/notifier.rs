use std::collections::HashMap;
use std::sync::Arc;

use syathir_core::{Result, SyathirError};
use crate::mail::Mail;

#[cfg(feature = "database-notification")]
use crate::notify::channels::SqlDatabaseChannel;
use crate::notify::channels::{
    CustomChannel, DatabaseChannel, LogDatabase, LogWebhookChannel, WebhookChannel,
};
use crate::notify::notification::{Channel, DatabaseNotification, Notifiable, Notification};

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

    /// Create an isolated testing fake with in-memory persistence.
    pub fn fake() -> (Self, crate::notify::fake::NotifierFake) {
        let fake = crate::notify::fake::NotifierFake::new();
        let notifier = fake.notifier();
        (notifier, fake)
    }

    pub fn with_mail(mut self, mail: Mail) -> Self {
        self.mail = Some(mail);
        self
    }

    pub fn with_database(mut self, db: Arc<dyn DatabaseChannel>) -> Self {
        self.database = Some(db);
        self
    }

    #[cfg(feature = "database-notification")]
    pub fn with_sql_database(mut self, db: syathir_orm::DatabaseConnection) -> Self {
        self.database = Some(Arc::new(SqlDatabaseChannel::new(db)));
        self
    }

    #[cfg(feature = "database-notification")]
    /// Attach a SQL database notification channel directly from a [`syathir_orm::Db`] handle.
    pub fn with_db(self, db: &syathir_orm::Db) -> Self {
        self.with_sql_database(db.conn.clone())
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
            if !n.should_send(notifiable, &channel) {
                tracing::debug!(channel = ?channel, "Skipping notification delivery: should_send returned false");
                continue;
            }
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
                        if let Some(data) = n.to_database(notifiable).await? {
                            db.store(DatabaseNotification::new(notifiable.key(), data))
                                .await?;
                        }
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
                    let custom_channel = self.custom_channels.get(&name).ok_or_else(|| {
                        SyathirError::Config(format!(
                            "Custom notification channel '{name}' is not registered"
                        ))
                    })?;
                    if let Some(payload) = n.to_custom(&name, notifiable).await? {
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
