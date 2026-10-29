use async_trait::async_trait;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use syathir_core::Result;
use syathir_notify::{
    Channel, CustomChannel, MemoryDatabase, Notifiable, Notification, Notifier,
};

struct User {
    id: String,
    email: String,
}

impl Notifiable for User {
    fn route_notification_for_mail(&self) -> Option<String> {
        Some(self.email.clone())
    }

    fn key(&self) -> String {
        self.id.clone()
    }
}

struct OrderShippedNotification {
    order_id: String,
}

#[async_trait]
impl Notification for OrderShippedNotification {
    fn via(&self) -> Vec<Channel> {
        vec![
            Channel::Database,
            Channel::Custom("sms".into()),
        ]
    }

    async fn to_database(&self, _notifiable: &dyn Notifiable) -> Result<Option<serde_json::Value>> {
        Ok(Some(json!({
            "order_id": self.order_id,
            "status": "shipped",
        })))
    }

    async fn to_custom(
        &self,
        channel: &str,
        _notifiable: &dyn Notifiable,
    ) -> Result<Option<serde_json::Value>> {
        if channel == "sms" {
            Ok(Some(json!({
                "text": format!("Your order {} has shipped!", self.order_id),
            })))
        } else {
            Ok(None)
        }
    }
}

struct MockSmsChannel {
    sent_count: Arc<AtomicUsize>,
}

#[async_trait]
impl CustomChannel for MockSmsChannel {
    async fn send(&self, _notifiable: &dyn Notifiable, data: serde_json::Value) -> Result<()> {
        assert!(data["text"].as_str().unwrap().contains("shipped"));
        self.sent_count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn test_memory_database_channel_lifecycle() {
    let mem_db = MemoryDatabase::new();
    let user = User {
        id: "user-100".into(),
        email: "user@example.com".into(),
    };

    let notifier = Notifier::new().with_database(mem_db.clone());

    // Before sending
    assert_eq!(mem_db.for_user("user-100").await.len(), 0);

    // Send only via database channel
    struct DbOnlyNotification;
    #[async_trait]
    impl Notification for DbOnlyNotification {
        fn via(&self) -> Vec<Channel> {
            vec![Channel::Database]
        }
        async fn to_database(&self, _notifiable: &dyn Notifiable) -> Result<Option<serde_json::Value>> {
            Ok(Some(json!({ "type": "welcome" })))
        }
    }

    notifier.send(&user, DbOnlyNotification).await.unwrap();

    let rows = mem_db.for_user("user-100").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].data["type"], "welcome");
    assert!(!rows[0].read);

    // Check unread count
    assert_eq!(mem_db.unread_for_user("user-100").await.len(), 1);

    // Mark as read
    let marked = mem_db.mark_as_read(&rows[0].id).await;
    assert!(marked);
    assert_eq!(mem_db.unread_for_user("user-100").await.len(), 0);
}

#[tokio::test]
async fn test_multi_channel_and_custom_channel_dispatch() {
    let mem_db = MemoryDatabase::new();
    let sms_counter = Arc::new(AtomicUsize::new(0));

    let notifier = Notifier::new()
        .with_database(mem_db.clone())
        .with_custom_channel("sms", Arc::new(MockSmsChannel {
            sent_count: sms_counter.clone(),
        }));

    let user = User {
        id: "user-200".into(),
        email: "u200@example.com".into(),
    };

    let notification = OrderShippedNotification {
        order_id: "ORD-888".into(),
    };

    notifier.send(&user, notification).await.unwrap();

    // Verify stored in DB
    let rows = mem_db.for_user("user-200").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].data["order_id"], "ORD-888");

    // Verify sent via custom SMS channel
    assert_eq!(sms_counter.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn test_custom_channel_unregistered_fails_fast() {
    let notifier = Notifier::new(); // No "sms" channel registered
    let user = User {
        id: "user-300".into(),
        email: "u300@example.com".into(),
    };

    let notification = OrderShippedNotification {
        order_id: "ORD-777".into(),
    };

    let res = notifier.send(&user, notification).await;
    assert!(res.is_err(), "Must return Err when custom channel is not registered");
}
