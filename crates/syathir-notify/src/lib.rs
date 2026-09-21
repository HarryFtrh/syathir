//! Notifications — multi-channel notify.
//!
//! Channels: mail + database (log/memory). Apps plug extra channels.

#![forbid(unsafe_code)]

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};
use syathir_core::Result;
use syathir_mail::{Mail, Mailable, Message};
use tokio::sync::RwLock;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Mail,
    Database,
}

/// Stored database notification row.
#[derive(Clone, Debug)]
pub struct DatabaseNotification {
    pub notifiable_id: String,
    pub data: Value,
    pub read: bool,
}

/// Pluggable database channel store.
#[async_trait]
pub trait DatabaseChannel: Send + Sync {
    async fn store(&self, row: DatabaseNotification) -> Result<()>;
}

/// In-memory database channel (tests).
#[derive(Default)]
pub struct MemoryDatabase {
    pub rows: RwLock<Vec<DatabaseNotification>>,
}

impl MemoryDatabase {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub async fn for_user(&self, id: &str) -> Vec<DatabaseNotification> {
        self.rows
            .read()
            .await
            .iter()
            .filter(|r| r.notifiable_id == id)
            .cloned()
            .collect()
    }
}

#[async_trait]
impl DatabaseChannel for MemoryDatabase {
    async fn store(&self, row: DatabaseNotification) -> Result<()> {
        self.rows.write().await.push(row);
        Ok(())
    }
}

/// Logs database notifications.
pub struct LogDatabase;

#[async_trait]
impl DatabaseChannel for LogDatabase {
    async fn store(&self, row: DatabaseNotification) -> Result<()> {
        tracing::info!(
            notifiable = %row.notifiable_id,
            data = %row.data,
            "notification stored (log database channel)"
        );
        Ok(())
    }
}

/// Dispatcher — `Notification::send(user, n)`.
#[derive(Clone)]
pub struct Notifier {
    mail: Option<Mail>,
    database: Option<Arc<dyn DatabaseChannel>>,
}

impl Notifier {
    pub fn new() -> Self {
        Self {
            mail: Some(Mail::log()),
            database: Some(Arc::new(LogDatabase)),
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
                        db.store(DatabaseNotification {
                            notifiable_id: notifiable.key(),
                            data,
                            read: false,
                        })
                        .await?;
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

/// Wrap a [`Message`] as a one-off mailable (used internally / apps).
pub struct RawMail(pub Message);

#[async_trait]
impl Mailable for RawMail {
    async fn envelope(&self) -> Result<Message> {
        Ok(self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syathir_mail::MemoryMailer;

    struct User {
        id: i64,
        email: String,
    }

    impl Notifiable for User {
        fn route_notification_for_mail(&self) -> Option<String> {
            Some(self.email.clone())
        }
        fn key(&self) -> String {
            self.id.to_string()
        }
    }

    struct InvoicePaid {
        amount: i64,
    }

    #[async_trait]
    impl Notification for InvoicePaid {
        fn via(&self) -> Vec<Channel> {
            vec![Channel::Mail, Channel::Database]
        }

        async fn to_mail(&self, notifiable: &dyn Notifiable) -> Result<Option<Message>> {
            let to = notifiable.route_notification_for_mail().unwrap();
            Ok(Some(
                Message::to(to)
                    .subject("Invoice paid")
                    .body(format!("Amount: {}", self.amount)),
            ))
        }

        async fn to_database(&self, notifiable: &dyn Notifiable) -> Result<Option<Value>> {
            let _ = notifiable;
            Ok(Some(json!({ "amount": self.amount, "type": "invoice_paid" })))
        }
    }

    #[tokio::test]
    async fn fans_out_mail_and_database() {
        let mail_store = MemoryMailer::new();
        let db_store = MemoryDatabase::new();
        let notifier = Notifier::new()
            .with_mail(Mail::memory(mail_store.clone()))
            .with_database(db_store.clone());

        let user = User {
            id: 7,
            email: "u@x.com".into(),
        };
        notifier
            .send(&user, InvoicePaid { amount: 4200 })
            .await
            .unwrap();

        assert!(mail_store.assert_sent_to("u@x.com").await);
        let rows = db_store.for_user("7").await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].data["amount"], 4200);
    }
}
