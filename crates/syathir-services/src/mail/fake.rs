use crate::mail::{Mailer, MemoryMailer, Message};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct MailFake {
    inner: Arc<MemoryMailer>,
}

impl MailFake {
    pub fn new() -> Self {
        Self {
            inner: MemoryMailer::new(),
        }
    }

    pub fn mailer(&self) -> Arc<dyn Mailer> {
        self.inner.clone()
    }

    pub async fn sent_messages(&self) -> Vec<Message> {
        self.inner.all().await
    }

    pub async fn count(&self) -> usize {
        self.inner.all().await.len()
    }

    pub async fn assert_sent_to(&self, to_addr: &str) {
        let msgs = self.inner.all().await;
        assert!(
            msgs.iter().any(|m| m.to.iter().any(|t| t == to_addr)),
            "Expected email sent to `{}` but found recipients: {:?}",
            to_addr,
            msgs.iter().flat_map(|m| &m.to).collect::<Vec<_>>()
        );
    }

    pub async fn assert_sent_subject(&self, expected_subject: &str) {
        let msgs = self.inner.all().await;
        assert!(
            msgs.iter().any(|m| m.subject == expected_subject),
            "Expected email with subject `{}` but found: {:?}",
            expected_subject,
            msgs.iter().map(|m| &m.subject).collect::<Vec<_>>()
        );
    }

    pub async fn assert_sent_reply_to(&self, expected_reply_to: &str) {
        let msgs = self.inner.all().await;
        assert!(
            msgs.iter()
                .any(|m| m.reply_to.as_deref() == Some(expected_reply_to)),
            "Expected email with reply-to `{}` but found: {:?}",
            expected_reply_to,
            msgs.iter().map(|m| &m.reply_to).collect::<Vec<_>>()
        );
    }

    pub async fn assert_sent_times(&self, times: usize) {
        let actual = self.count().await;
        assert_eq!(
            actual, times,
            "Expected {} emails to have been sent, but found {}.",
            times, actual
        );
    }

    pub async fn assert_nothing_sent(&self) {
        let actual = self.count().await;
        assert_eq!(
            actual, 0,
            "Expected no emails to have been sent, but found {}.",
            actual
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::Mail;

    #[tokio::test]
    async fn test_mail_fake_assertions() {
        let fake = MailFake::new();
        fake.assert_nothing_sent().await;

        let mail = Mail::new(fake.mailer());
        mail.raw(
            Message::to("user@example.com")
                .reply_to("support@example.com")
                .subject("Welcome!")
                .body("Hello, user!"),
        )
        .await
        .unwrap();

        fake.assert_sent_times(1).await;
        fake.assert_sent_to("user@example.com").await;
        fake.assert_sent_reply_to("support@example.com").await;
        fake.assert_sent_subject("Welcome!").await;
    }
}
