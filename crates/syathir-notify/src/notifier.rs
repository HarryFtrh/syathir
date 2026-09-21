use std::sync::Arc;

use serde_json::json;
use syathir_core::Result;
use syathir_mail::Mail;

use crate::channels::{DatabaseChannel, LogDatabase};
#[cfg(feature = "database-channel")]
use crate::channels::SqlDatabaseChannel;
use crate::notification::{Channel, DatabaseNotification, Notifiable, Notification};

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

    #[cfg(feature = "database-channel")]
    pub fn with_sql_database(mut self, db: sea_orm::DatabaseConnection) -> Self {
        self.database = Some(Arc::new(SqlDatabaseChannel::new(db)));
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
