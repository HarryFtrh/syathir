//! Mail — `Mailable` + pluggable mailers.
//!
//! Real SMTP is app-configured; the kit ships Log + Memory drivers for DX/tests.

#![forbid(unsafe_code)]

use std::sync::Arc;

use async_trait::async_trait;
use syathir_core::Result;
use tokio::sync::RwLock;

/// Outgoing email message.
#[derive(Clone, Debug, Default)]
pub struct Message {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub from: Option<String>,
    pub subject: String,
    pub body: String,
    pub html: bool,
}

fn sanitize_header(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '\r' && *c != '\n')
        .collect::<String>()
        .trim()
        .to_string()
}

impl Message {
    pub fn to(addr: impl Into<String>) -> Self {
        Self {
            to: vec![sanitize_header(&addr.into())],
            ..Default::default()
        }
    }

    pub fn subject(mut self, s: impl Into<String>) -> Self {
        self.subject = sanitize_header(&s.into());
        self
    }

    pub fn body(mut self, s: impl Into<String>) -> Self {
        self.body = s.into();
        self
    }

    pub fn html(mut self, s: impl Into<String>) -> Self {
        self.body = s.into();
        self.html = true;
        self
    }

    pub fn from(mut self, addr: impl Into<String>) -> Self {
        self.from = Some(sanitize_header(&addr.into()));
        self
    }

    pub fn cc(mut self, addr: impl Into<String>) -> Self {
        self.cc.push(sanitize_header(&addr.into()));
        self
    }

    pub fn bcc(mut self, addr: impl Into<String>) -> Self {
        self.bcc.push(sanitize_header(&addr.into()));
        self
    }
}

/// Build an outgoing mail message.
#[async_trait]
pub trait Mailable: Send + Sync {
    async fn envelope(&self) -> Result<Message>;
}

/// Transport driver.
#[async_trait]
pub trait Mailer: Send + Sync {
    async fn send(&self, message: Message) -> Result<()>;
}

/// Facade — `Mail::send(mailable)`.
pub struct Mail {
    mailer: Arc<dyn Mailer>,
}

impl Mail {
    pub fn new(mailer: Arc<dyn Mailer>) -> Self {
        Self { mailer }
    }

    pub fn log() -> Self {
        Self::new(Arc::new(LogMailer))
    }

    pub fn memory(store: Arc<MemoryMailer>) -> Self {
        Self::new(store)
    }

    pub async fn send<M: Mailable>(&self, mailable: M) -> Result<()> {
        let msg = mailable.envelope().await?;
        self.mailer.send(msg).await
    }

    pub async fn raw(&self, message: Message) -> Result<()> {
        self.mailer.send(message).await
    }
}

/// Logs mail instead of sending (local default).
pub struct LogMailer;

#[async_trait]
impl Mailer for LogMailer {
    async fn send(&self, message: Message) -> Result<()> {
        tracing::info!(
            to = ?message.to,
            subject = %message.subject,
            html = message.html,
            "mail sent (log driver)"
        );
        tracing::debug!(body = %message.body, "mail body");
        Ok(())
    }
}

/// Captures messages for assertions.
#[derive(Default)]
pub struct MemoryMailer {
    pub messages: RwLock<Vec<Message>>,
}

impl MemoryMailer {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub async fn all(&self) -> Vec<Message> {
        self.messages.read().await.clone()
    }

    pub async fn clear(&self) {
        self.messages.write().await.clear();
    }

    pub async fn assert_sent_to(&self, addr: &str) -> bool {
        self.messages
            .read()
            .await
            .iter()
            .any(|m| m.to.iter().any(|t| t == addr))
    }
}

#[async_trait]
impl Mailer for MemoryMailer {
    async fn send(&self, message: Message) -> Result<()> {
        self.messages.write().await.push(message);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct WelcomeMail {
        email: String,
    }

    #[async_trait]
    impl Mailable for WelcomeMail {
        async fn envelope(&self) -> Result<Message> {
            Ok(Message::to(self.email.clone())
                .subject("Welcome")
                .body("Hello from Syathir"))
        }
    }

    #[tokio::test]
    async fn memory_mailer_captures() {
        let store = MemoryMailer::new();
        let mail = Mail::memory(store.clone());
        mail.send(WelcomeMail {
            email: "a@b.c".into(),
        })
        .await
        .unwrap();
        assert!(store.assert_sent_to("a@b.c").await);
        assert_eq!(store.all().await[0].subject, "Welcome");
    }

    #[test]
    fn test_crlf_header_injection_sanitization() {
        let msg = Message::to("victim@example.com\r\nBcc: evil@attacker.com")
            .subject("Hello\r\nInjected-Header: bad")
            .from("sender@example.com\nAnother-Header: exploit")
            .cc("cc@example.com\r\n")
            .bcc("bcc@example.com\n");

        assert_eq!(msg.to[0], "victim@example.comBcc: evil@attacker.com");
        assert_eq!(msg.subject, "HelloInjected-Header: bad");
        assert_eq!(msg.from.as_deref(), Some("sender@example.comAnother-Header: exploit"));
        assert_eq!(msg.cc[0], "cc@example.com");
        assert_eq!(msg.bcc[0], "bcc@example.com");
    }
}
