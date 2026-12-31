pub mod channels;
pub mod fake;
pub mod notification;
pub mod notifier;

pub use fake::NotifierFake;

#[cfg(feature = "database-notification")]
pub use channels::SqlDatabaseChannel;
pub use channels::{
    BroadcastChannel, BroadcastPublisher, CustomChannel, DatabaseChannel, LogDatabase,
    LogWebhookChannel, MemoryDatabase, MemoryWebhookChannel, WebhookChannel,
};
#[cfg(feature = "http-client")]
pub use channels::{
    HttpWebhookChannel, SlackChannel, TelegramChannel, WebhookDeliveryResult, WhatsAppChannel,
};
pub use notification::{Channel, DatabaseNotification, Notifiable, Notification, RawMail};
pub use notifier::Notifier;

#[cfg(feature = "http")]
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for Notifier {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts.extensions.get::<Self>().cloned().ok_or((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Notifier extension missing — call app.with_notifier(notifier)",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::{Mail, MemoryMailer, Message};
    use async_trait::async_trait;
    use serde_json::{json, Value};
    use syathir_core::Result;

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

    #[cfg(feature = "database-notification")]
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

    struct WebhookNotification {
        event: String,
    }

    #[async_trait]
    impl Notification for WebhookNotification {
        fn via(&self) -> Vec<Channel> {
            vec![Channel::Webhook, Channel::Custom("slack".into())]
        }

        async fn to_webhook(&self, notifiable: &dyn Notifiable) -> Result<Option<Value>> {
            Ok(Some(json!({
                "user": notifiable.key(),
                "event": self.event,
            })))
        }

        async fn to_database(&self, notifiable: &dyn Notifiable) -> Result<Option<Value>> {
            Ok(Some(json!({
                "slack_msg": format!("User {} triggered {}", notifiable.key(), self.event)
            })))
        }
    }

    struct MockSlackChannel {
        messages: tokio::sync::RwLock<Vec<String>>,
    }

    #[async_trait]
    impl CustomChannel for MockSlackChannel {
        async fn send(&self, _notifiable: &dyn Notifiable, payload: Value) -> Result<()> {
            let msg = payload["slack_msg"].as_str().unwrap().to_string();
            self.messages.write().await.push(msg);
            Ok(())
        }
    }

    struct WebhookUser {
        id: String,
        webhook_endpoint: String,
    }

    impl Notifiable for WebhookUser {
        fn route_notification_for_mail(&self) -> Option<String> {
            None
        }
        fn route_notification_for_webhook(&self) -> Option<String> {
            Some(self.webhook_endpoint.clone())
        }
        fn key(&self) -> String {
            self.id.clone()
        }
    }

    #[tokio::test]
    async fn test_webhook_and_custom_channel_dispatch() {
        let webhook_store = MemoryWebhookChannel::new();
        let slack_channel = std::sync::Arc::new(MockSlackChannel {
            messages: tokio::sync::RwLock::new(Vec::new()),
        });

        let notifier = Notifier::new()
            .with_webhook(webhook_store.clone())
            .with_custom_channel("slack", slack_channel.clone());

        let user = WebhookUser {
            id: "user-999".into(),
            webhook_endpoint: "https://api.acme.corp/webhooks".into(),
        };

        notifier
            .send(
                &user,
                WebhookNotification {
                    event: "order.completed".into(),
                },
            )
            .await
            .unwrap();

        let webhooks = webhook_store.all().await;
        assert_eq!(webhooks.len(), 1);
        assert_eq!(webhooks[0].0, "https://api.acme.corp/webhooks");
        assert_eq!(webhooks[0].1["event"], "order.completed");
        assert_eq!(webhooks[0].1["user"], "user-999");

        let slack_msgs = slack_channel.messages.read().await;
        assert_eq!(slack_msgs.len(), 1);
        assert_eq!(slack_msgs[0], "User user-999 triggered order.completed");
    }

    #[cfg(feature = "http-client")]
    #[tokio::test]
    async fn test_http_webhook_channel_helpers() {
        let slack = HttpWebhookChannel::slack("System alert: high load");
        assert_eq!(slack["text"], "System alert: high load");

        let discord = HttpWebhookChannel::discord("New signup registered");
        assert_eq!(discord["content"], "New signup registered");

        let channel = HttpWebhookChannel::new();
        let _ = channel.clone();
    }

    struct ConditionalNotification;

    #[async_trait]
    impl Notification for ConditionalNotification {
        fn via(&self) -> Vec<Channel> {
            vec![Channel::Mail, Channel::Database]
        }

        fn should_send(&self, _notifiable: &dyn Notifiable, channel: &Channel) -> bool {
            matches!(channel, Channel::Database)
        }

        async fn to_mail(&self, notifiable: &dyn Notifiable) -> Result<Option<Message>> {
            let to = notifiable.route_notification_for_mail().unwrap();
            Ok(Some(Message::to(to).subject("Suppressed").body("Test")))
        }

        async fn to_database(&self, _notifiable: &dyn Notifiable) -> Result<Option<Value>> {
            Ok(Some(json!({ "allowed": true })))
        }
    }

    #[tokio::test]
    async fn test_notification_should_send_filter() {
        let mail_store = MemoryMailer::new();
        let db_store = MemoryDatabase::new();
        let notifier = Notifier::new()
            .with_mail(Mail::memory(mail_store.clone()))
            .with_database(db_store.clone());

        let user = User {
            id: 88,
            email: "u88@x.com".into(),
        };
        notifier.send(&user, ConditionalNotification).await.unwrap();

        assert!(!mail_store.assert_sent_to("u88@x.com").await);

        let rows = db_store.for_user("88").await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].data["allowed"], true);
    }

    struct RealtimeOrderAlert;

    #[async_trait]
    impl Notification for RealtimeOrderAlert {
        fn via(&self) -> Vec<Channel> {
            vec![Channel::Database, Channel::Broadcast]
        }

        async fn to_database(&self, _notifiable: &dyn Notifiable) -> Result<Option<Value>> {
            Ok(Some(json!({ "event": "order.paid", "order_id": 42 })))
        }
    }

    #[tokio::test]
    async fn test_broadcast_channel_fans_out_with_database() {
        let db_store = MemoryDatabase::new();
        let published =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String, Value)>::new()));
        let sink = published.clone();
        let broadcast = BroadcastChannel::with_callback(move |ch, ev, payload| {
            sink.lock()
                .unwrap()
                .push((ch.to_string(), ev.to_string(), payload));
        });

        let notifier = Notifier::new()
            .with_database(db_store.clone())
            .with_broadcast(std::sync::Arc::new(broadcast));

        let user = User {
            id: 77,
            email: "u77@x.com".into(),
        };
        notifier.send(&user, RealtimeOrderAlert).await.unwrap();

        assert_eq!(db_store.for_user("77").await.len(), 1);
        let events = published.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "private-user.77");
        assert_eq!(events[0].1, "order.paid");
        assert_eq!(events[0].2["order_id"], 42);
    }
}
