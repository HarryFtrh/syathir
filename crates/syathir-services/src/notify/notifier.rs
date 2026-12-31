use std::collections::HashMap;
use std::sync::Arc;

use crate::mail::Mail;
use syathir_core::{Result, SyathirError};

#[cfg(feature = "database-notification")]
use crate::notify::channels::SqlDatabaseChannel;
use crate::notify::channels::{
    CustomChannel, DatabaseChannel, LogDatabase, LogWebhookChannel, WebhookChannel,
};
use crate::notify::notification::{Channel, DatabaseNotification, Notifiable, Notification};

/// `Notifier` type for notifier.
#[derive(Clone)]
pub struct Notifier {
    mail: Option<Mail>,
    database: Option<Arc<dyn DatabaseChannel>>,
    webhook: Option<Arc<dyn WebhookChannel>>,
    broadcast: Option<Arc<dyn CustomChannel>>,
    custom_channels: HashMap<String, Arc<dyn CustomChannel>>,
}

impl Notifier {
    pub fn new() -> Self {
        Self {
            mail: Some(Mail::log()),
            database: Some(Arc::new(LogDatabase)),
            webhook: Some(Arc::new(LogWebhookChannel)),
            broadcast: None,
            custom_channels: HashMap::new(),
        }
    }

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
    pub fn with_db(self, db: &syathir_orm::Db) -> Self {
        self.with_sql_database(db.conn.clone())
    }

    pub fn with_webhook(mut self, webhook: Arc<dyn WebhookChannel>) -> Self {
        self.webhook = Some(webhook);
        self
    }

    pub fn with_broadcast(mut self, broadcast: Arc<dyn CustomChannel>) -> Self {
        self.broadcast = Some(broadcast);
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
        let channels: Vec<Channel> = n
            .via()
            .into_iter()
            .filter(|channel| {
                let allow = n.should_send(notifiable, channel);
                if !allow {
                    tracing::debug!(channel = ?channel, "Skipping notification delivery: should_send returned false");
                }
                allow
            })
            .collect();

        let n_ref = &n;
        let futs = channels.into_iter().map(|channel| async move {
            match channel {
                Channel::Mail => {
                    if let Some(mail) = &self.mail {
                        if let Some(msg) = n_ref.to_mail(notifiable).await? {
                            mail.raw(msg).await?;
                        }
                    }
                    Ok(())
                }
                Channel::Database => {
                    if let Some(db) = &self.database {
                        if let Some(data) = n_ref.to_database(notifiable).await? {
                            db.store(DatabaseNotification::new(notifiable.key(), data))
                                .await?;
                        }
                    }
                    Ok(())
                }
                Channel::Webhook => {
                    if let Some(webhook) = &self.webhook {
                        if let Some(payload) = n_ref.to_webhook(notifiable).await? {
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
                    Ok(())
                }
                Channel::Broadcast => {
                    let broadcast = self.broadcast.as_ref().ok_or_else(|| {
                        SyathirError::Config(
                            "Broadcast notification channel is not configured on Notifier".into(),
                        )
                    })?;
                    if let Some(payload) = n_ref.to_broadcast(notifiable).await? {
                        broadcast.send(notifiable, payload).await?;
                    }
                    Ok(())
                }
                Channel::Custom(name) => {
                    let custom_channel = self.custom_channels.get(&name).ok_or_else(|| {
                        SyathirError::Config(format!(
                            "Custom notification channel '{name}' is not registered"
                        ))
                    })?;
                    if let Some(payload) = n_ref.to_custom(&name, notifiable).await? {
                        custom_channel.send(notifiable, payload).await?;
                    }
                    Ok(())
                }
            }
        });

        let outcomes = futures_util::future::join_all(futs).await;
        let mut first_err: Option<SyathirError> = None;
        for res in outcomes {
            if let Err(err) = res {
                tracing::error!(error = %err, "Notification channel delivery failed");
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }

        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }
}

impl Default for Notifier {
    fn default() -> Self {
        Self::new()
    }
}
