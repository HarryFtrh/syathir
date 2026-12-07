//! Testing fake for Syathir Notifications.

use std::sync::Arc;
use crate::notify::channels::MemoryDatabase;
use crate::notify::notification::DatabaseNotification;
use crate::notify::notifier::Notifier;

/// Notification fake recording sent notifications for assertions.
#[derive(Clone, Default)]
pub struct NotifierFake {
    db: Arc<MemoryDatabase>,
}

impl NotifierFake {
    pub fn new() -> Self {
        Self {
            db: MemoryDatabase::new(),
        }
    }

    /// Build a configured [`Notifier`] wired to this fake.
    pub fn notifier(&self) -> Notifier {
        Notifier::new().with_database(self.db.clone())
    }

    /// Retrieve all notifications delivered to the database channel.
    pub async fn notifications_for(&self, notifiable_key: &str) -> Vec<DatabaseNotification> {
        self.db.for_user(notifiable_key).await
    }

    /// Total count of notifications sent across all recipients.
    pub async fn count(&self, notifiable_key: &str) -> usize {
        self.db.for_user(notifiable_key).await.len()
    }

    /// Assert that at least one notification was sent to a specific notifiable.
    pub async fn assert_sent_to(&self, notifiable_key: &str) {
        let items = self.db.for_user(notifiable_key).await;
        assert!(
            !items.is_empty(),
            "Expected at least one notification sent to `{}`, but found none.",
            notifiable_key
        );
    }

    /// Assert that exactly `times` notifications were sent to a specific notifiable.
    pub async fn assert_sent_times(&self, notifiable_key: &str, times: usize) {
        let items = self.db.for_user(notifiable_key).await;
        assert_eq!(
            items.len(), times,
            "Expected {} notifications sent to `{}`, but found {}.",
            times, notifiable_key, items.len()
        );
    }

    /// Assert that no notifications were sent to the given recipient.
    pub async fn assert_nothing_sent_to(&self, notifiable_key: &str) {
        let count = self.count(notifiable_key).await;
        assert_eq!(
            count, 0,
            "Expected no notifications sent to `{}`, but found {}.",
            notifiable_key, count
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::notification::{Channel, Notifiable, Notification};
    use async_trait::async_trait;
    use serde_json::json;
    use syathir_core::Result;

    struct TestUser {
        id: &'static str,
    }

    impl Notifiable for TestUser {
        fn key(&self) -> String {
            self.id.to_string()
        }
        fn route_notification_for_mail(&self) -> Option<String> {
            None
        }
    }

    struct WelcomeNotification;

    #[async_trait]
    impl Notification for WelcomeNotification {
        fn via(&self) -> Vec<Channel> {
            vec![Channel::Database]
        }
        async fn to_database(&self, _notifiable: &dyn Notifiable) -> Result<Option<serde_json::Value>> {
            Ok(Some(json!({"msg": "Welcome to Syathir!"})))
        }
    }

    #[tokio::test]
    async fn test_notifier_fake_assertions() {
        let fake = NotifierFake::new();
        let user = TestUser { id: "user_42" };

        fake.assert_nothing_sent_to("user_42").await;

        let notifier = fake.notifier();
        notifier.send(&user, WelcomeNotification).await.unwrap();

        fake.assert_sent_to("user_42").await;
        fake.assert_sent_times("user_42", 1).await;
        assert_eq!(fake.count("user_42").await, 1);
    }
}
