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
    assert_eq!(
        msg.from.as_deref(),
        Some("sender@example.comAnother-Header: exploit")
    );
    assert_eq!(msg.cc[0], "cc@example.com");
    assert_eq!(msg.bcc[0], "bcc@example.com");
}

#[test]
fn test_smtp_config_builder() {
    let config = SmtpConfig::new("smtp.postmarkapp.com", 587)
        .with_credentials("api_token", "api_token")
        .from_address("notifications@example.com")
        .starttls(true);

    assert_eq!(config.host, "smtp.postmarkapp.com");
    assert_eq!(config.port, 587);
    assert_eq!(config.username.as_deref(), Some("api_token"));
    assert_eq!(config.password.as_deref(), Some("api_token"));
    assert_eq!(
        config.from_address.as_deref(),
        Some("notifications@example.com")
    );
    assert!(config.starttls);
}

#[tokio::test]
async fn test_message_attachments_in_memory_and_file() {
    let msg = Message::to("client@example.com")
        .subject("Monthly Invoice")
        .body("Please find your invoice attached.")
        .attach("invoice.pdf", "application/pdf", b"%PDF-1.4...".to_vec())
        .attach(
            "notes.txt",
            "text/plain",
            b"Thank you for your business!".to_vec(),
        );

    assert_eq!(msg.attachments.len(), 2);
    assert_eq!(msg.attachments[0].filename, "invoice.pdf");
    assert_eq!(msg.attachments[0].content_type, "application/pdf");
    assert_eq!(msg.attachments[0].data, b"%PDF-1.4...".to_vec());

    let store = MemoryMailer::new();
    let mail = Mail::memory(store.clone());
    mail.raw(msg).await.unwrap();

    let sent = store.all().await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].attachments.len(), 2);
}

#[test]
fn test_attachment_crlf_sanitization_and_from_config_validation() {
    let att = Attachment::new("report\r\n.pdf", "application/pdf\r\nX-Evil: 1", vec![1, 2]);
    assert_eq!(att.filename, "report.pdf");
    assert_eq!(att.content_type, "application/pdfX-Evil: 1");

    let mut cfg = syathir_core::config::MailConfig {
        driver: "memory".into(),
        ..Default::default()
    };
    assert!(Mail::from_config(&cfg).is_ok());

    cfg.driver = "invalid_driver".into();
    assert!(Mail::from_config(&cfg).is_err());
}

#[cfg(feature = "mail-queue")]
#[tokio::test]
async fn test_send_queued_mail() {
    use crate::queue::Queue;

    struct WelcomeMail {
        email: String,
    }

    #[async_trait]
    impl Mailable for WelcomeMail {
        async fn envelope(&self) -> Result<Message> {
            Ok(Message::to(&self.email).subject("Welcome!").body("Hello!"))
        }
    }

    let queue = crate::queue::MemoryQueue::new();
    let memory_store = MemoryMailer::new();
    let mail = Mail::memory(memory_store.clone());

    {
        let mut guard = QUEUED_MAILER
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = None;
    }
    let unconfigured_job = SendQueuedMailJob {
        message: Message::to("nobody@example.com")
            .subject("Test")
            .body("Body"),
    };
    let err = crate::queue::Job::handle(&unconfigured_job)
        .await
        .unwrap_err();
    assert!(matches!(err, syathir_core::SyathirError::Config(_)));

    mail.send_queued(
        &queue,
        WelcomeMail {
            email: "user@example.com".into(),
        },
    )
    .await
    .unwrap();

    assert_eq!(queue.len().await, 1);

    let registry = crate::queue::JobRegistry::new();
    register_mail_jobs(&registry, mail);

    let popped = queue.pop().await.unwrap().unwrap();
    assert_eq!(popped.job_name(), "send_queued_mail");
    let payload = popped.serialize_payload().unwrap();
    registry
        .execute("send_queued_mail", &payload)
        .await
        .unwrap();

    let delivered = memory_store.all().await;
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].to, vec!["user@example.com"]);
    assert_eq!(delivered[0].subject, "Welcome!");
}

#[tokio::test]
async fn pending_mail_fluent_builder_and_header_control_char_sanitization() {
    let store = MemoryMailer::new();
    let mail = Mail::memory(store.clone());

    mail.to("alice@example.com\r\nBcc: evil@attacker.com\0")
        .subject("Invoice #1\x07\r\nX-Injected: 1")
        .html("<b>Paid</b>")
        .send()
        .await
        .unwrap();

    let delivered = store.all().await;
    assert_eq!(delivered.len(), 1);
    assert!(!delivered[0].to[0].contains('\r'));
    assert!(!delivered[0].to[0].contains('\n'));
    assert!(!delivered[0].to[0].contains('\0'));
    assert!(!delivered[0].subject.contains('\x07'));
    assert!(delivered[0].html);
    assert_eq!(guess_mime_type("photo.webp"), "image/webp");
}

#[test]
fn test_comma_injection_sanitization_and_smtp_debug_redaction() {
    let msg = Message::to("victim@a.com, attacker@b.com")
        .cc("cc1@a.com, evil@b.com")
        .bcc("bcc1@a.com, evil@b.com")
        .from("from@a.com, evil@b.com")
        .reply_to("reply@a.com, evil@b.com");

    assert!(!msg.to[0].contains(','));
    assert!(!msg.cc[0].contains(','));
    assert!(!msg.bcc[0].contains(','));
    assert!(!msg.from.as_deref().unwrap().contains(','));
    assert!(!msg.reply_to.as_deref().unwrap().contains(','));

    let raw_json = r#"{
            "to": ["victim@a.com, attacker@b.com\r\n"],
            "cc": [],
            "bcc": [],
            "from": "sender@a.com, evil@b.com",
            "reply_to": null,
            "subject": "Hi\r\nBcc: evil@b.com",
            "body": "Body",
            "html": false,
            "attachments": []
        }"#;
    let deserialized: Message = serde_json::from_str(raw_json).unwrap();
    let clean = deserialized.sanitized();
    assert!(!clean.to[0].contains(','));
    assert!(!clean.to[0].contains('\r'));
    assert!(!clean.from.as_deref().unwrap().contains(','));
    assert!(!clean.subject.contains('\r'));

    let cfg = SmtpConfig::new("smtp.example.com", 587)
        .with_credentials("user", "super-secret-smtp-password");
    let dbg = format!("{cfg:?}");
    assert!(dbg.contains("[REDACTED]"));
    assert!(!dbg.contains("super-secret-smtp-password"));
}
