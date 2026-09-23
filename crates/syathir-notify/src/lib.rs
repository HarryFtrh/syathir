//! Notifications — multi-channel notify.
//!
//! Channels: mail + database (log/memory/sql). Apps plug extra channels.

#![forbid(unsafe_code)]

pub mod channels;
pub mod notification;
pub mod notifier;

#[cfg(feature = "database-channel")]
pub use channels::SqlDatabaseChannel;
pub use channels::{DatabaseChannel, LogDatabase, MemoryDatabase};
pub use notification::{Channel, DatabaseNotification, Notifiable, Notification, RawMail};
pub use notifier::Notifier;

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use serde_json::{json, Value};
    use syathir_core::Result;
    use syathir_mail::{Mail, MemoryMailer, Message};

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
            Ok(Some(
                json!({ "amount": self.amount, "type": "invoice_paid" }),
            ))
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

    #[tokio::test]
    async fn test_memory_database_unread_and_mark_as_read() {
        let db = MemoryDatabase::new();
        let notif1 = DatabaseNotification::new("user-1", json!({"event": "welcome"}));
        let id1 = notif1.id.clone();
        let notif2 = DatabaseNotification::new("user-1", json!({"event": "promo"}));

        db.store(notif1).await.unwrap();
        db.store(notif2).await.unwrap();

        assert_eq!(db.for_user("user-1").await.len(), 2);
        assert_eq!(db.unread_for_user("user-1").await.len(), 2);

        assert!(db.mark_as_read(&id1).await);
        assert_eq!(db.unread_for_user("user-1").await.len(), 1);
    }

    #[cfg(feature = "database-channel")]
    #[tokio::test]
    async fn test_sql_database_channel_crud_and_counts() {
        let db_conn = syathir_orm::Db::connect("sqlite::memory:").await.unwrap();
        let channel = SqlDatabaseChannel::new(db_conn.conn);
        channel.ensure_table().await.unwrap();

        let notif1 = DatabaseNotification::new("user-42", json!({"title": "Order Placed"}));
        let id1 = notif1.id.clone();
        let notif2 = DatabaseNotification::new("user-42", json!({"title": "Order Shipped"}));

        channel.store(notif1).await.unwrap();
        channel.store(notif2).await.unwrap();

        let all = channel.for_user("user-42", 10).await.unwrap();
        assert_eq!(all.len(), 2);

        let unread_count = channel.unread_count("user-42").await.unwrap();
        assert_eq!(unread_count, 2);

        channel.mark_as_read(&id1).await.unwrap();
        let unread = channel.unread_for_user("user-42", 10).await.unwrap();
        assert_eq!(unread.len(), 1);
        assert_eq!(channel.unread_count("user-42").await.unwrap(), 1);

        channel.mark_all_as_read("user-42").await.unwrap();
        assert_eq!(channel.unread_count("user-42").await.unwrap(), 0);
    }
}
