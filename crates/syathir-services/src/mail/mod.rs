#[cfg(any(feature = "http-mail", all(feature = "mail", feature = "http-client")))]
pub mod http_driver;
#[cfg(any(feature = "http-mail", all(feature = "mail", feature = "http-client")))]
pub use http_driver::{HttpMailProvider, HttpMailer};

use std::sync::Arc;

use async_trait::async_trait;
use syathir_core::Result;
use tokio::sync::RwLock;

/// Open an attachment file refusing to follow a final-component symlink
/// (`O_NOFOLLOW` on Unix) via `syathir_core::open_file_nofollow`.
fn open_attachment_nofollow(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    syathir_core::open_file_nofollow(path)
}

/// `Attachment` type for mail.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Attachment {
    pub filename: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

fn sanitize_attachment_param(s: &str) -> String {
    s.chars()
        .filter(|c| {
            *c != '\r' && *c != '\n' && *c != '"' && *c != ';' && *c != '\0' && !c.is_control()
        })
        .collect::<String>()
        .trim()
        .to_string()
}

fn sanitize_attachment_content_type(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '\r' && *c != '\n' && *c != '"' && *c != '\0' && !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

impl Attachment {
    pub fn new(
        filename: impl Into<String>,
        content_type: impl Into<String>,
        data: Vec<u8>,
    ) -> Self {
        Self {
            filename: sanitize_attachment_param(&filename.into()),
            content_type: sanitize_attachment_content_type(&content_type.into()),
            data,
        }
    }
}

pub fn guess_mime_type(filename: &str) -> String {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".pdf") {
        "application/pdf".into()
    } else if lower.ends_with(".png") {
        "image/png".into()
    } else if lower.ends_with(".webp") {
        "image/webp".into()
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg".into()
    } else if lower.ends_with(".csv") {
        "text/csv".into()
    } else if lower.ends_with(".json") {
        "application/json".into()
    } else if lower.ends_with(".txt") {
        "text/plain".into()
    } else {
        "application/octet-stream".into()
    }
}

/// `Message` type for mail.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Message {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub from: Option<String>,
    pub reply_to: Option<String>,
    pub subject: String,
    pub body: String,
    pub html: bool,
    pub attachments: Vec<Attachment>,
}

pub(crate) fn sanitize_header(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '\r' && *c != '\n' && *c != '\0' && !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

pub(crate) fn sanitize_email_address(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '\r' && *c != '\n' && *c != '\0' && *c != ',' && !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

impl Message {
    pub fn to(addr: impl Into<String>) -> Self {
        Self {
            to: vec![sanitize_email_address(&addr.into())],
            ..Default::default()
        }
    }

    pub fn and_to(mut self, addr: impl Into<String>) -> Self {
        self.to.push(sanitize_email_address(&addr.into()));
        self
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
        self.from = Some(sanitize_email_address(&addr.into()));
        self
    }

    pub fn from_address(self, addr: impl Into<String>) -> Self {
        self.from(addr)
    }

    pub fn cc(mut self, addr: impl Into<String>) -> Self {
        self.cc.push(sanitize_email_address(&addr.into()));
        self
    }

    pub fn reply_to(mut self, addr: impl Into<String>) -> Self {
        self.reply_to = Some(sanitize_email_address(&addr.into()));
        self
    }

    pub fn bcc(mut self, addr: impl Into<String>) -> Self {
        self.bcc.push(sanitize_email_address(&addr.into()));
        self
    }

    pub fn sanitized(&self) -> Self {
        Self {
            to: self
                .to
                .iter()
                .map(|a| sanitize_email_address(a))
                .filter(|a| !a.is_empty())
                .collect(),
            cc: self
                .cc
                .iter()
                .map(|a| sanitize_email_address(a))
                .filter(|a| !a.is_empty())
                .collect(),
            bcc: self
                .bcc
                .iter()
                .map(|a| sanitize_email_address(a))
                .filter(|a| !a.is_empty())
                .collect(),
            from: self
                .from
                .as_deref()
                .map(sanitize_email_address)
                .filter(|a| !a.is_empty()),
            reply_to: self
                .reply_to
                .as_deref()
                .map(sanitize_email_address)
                .filter(|a| !a.is_empty()),
            subject: sanitize_header(&self.subject),
            body: self.body.clone(),
            html: self.html,
            attachments: self
                .attachments
                .iter()
                .map(|att| Attachment {
                    filename: sanitize_attachment_param(&att.filename),
                    content_type: sanitize_attachment_content_type(&att.content_type),
                    data: att.data.clone(),
                })
                .collect(),
        }
    }

    pub fn attach(
        mut self,
        filename: impl Into<String>,
        content_type: impl Into<String>,
        data: Vec<u8>,
    ) -> Self {
        self.attachments
            .push(Attachment::new(filename, content_type, data));
        self
    }

    pub fn attach_file(mut self, path: impl AsRef<std::path::Path>) -> std::io::Result<Self> {
        let max_bytes: u64 = syathir_core::env_parse("MAIL_MAX_ATTACHMENT_BYTES", 10 * 1024 * 1024)
            .unwrap_or(10 * 1024 * 1024);
        let p = path.as_ref();
        let meta = std::fs::symlink_metadata(p)?;
        if meta.file_type().is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Refusing to attach symlink file",
            ));
        }
        if meta.len() > max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "Attachment '{}' exceeds maximum size of {} bytes",
                    p.display(),
                    max_bytes
                ),
            ));
        }
        let filename = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment")
            .to_string();
        use std::io::Read;
        let file = open_attachment_nofollow(p)?;
        let mut data = Vec::new();
        file.take(max_bytes.saturating_add(1))
            .read_to_end(&mut data)?;
        if data.len() as u64 > max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "Attachment '{}' exceeds maximum size of {} bytes",
                    p.display(),
                    max_bytes
                ),
            ));
        }
        let content_type = guess_mime_type(&filename);
        self.attachments
            .push(Attachment::new(filename, content_type, data));
        Ok(self)
    }

    /// Attach a file strictly contained within `base_dir`, enforcing canonical containment,
    /// symlink rejection, and an explicit `max_bytes` ceiling.
    pub fn attach_file_in(
        mut self,
        base_dir: impl AsRef<std::path::Path>,
        rel_path: impl AsRef<std::path::Path>,
        max_bytes: u64,
    ) -> std::io::Result<Self> {
        let rel = rel_path.as_ref();
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Attachment path must be relative without '..'",
            ));
        }
        let canonical_base = std::fs::canonicalize(base_dir.as_ref())?;
        let candidate = canonical_base.join(rel);
        let meta = std::fs::symlink_metadata(&candidate)?;
        if meta.file_type().is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Refusing to attach symlink file",
            ));
        }
        let canonical_file = std::fs::canonicalize(&candidate)?;
        if !canonical_file.starts_with(&canonical_base) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Attachment path escapes base directory",
            ));
        }
        if meta.len() > max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("Attachment exceeds maximum size of {max_bytes} bytes"),
            ));
        }
        use std::io::Read;
        let file = open_attachment_nofollow(&canonical_file)?;
        let mut data = Vec::new();
        file.take(max_bytes.saturating_add(1))
            .read_to_end(&mut data)?;
        if data.len() as u64 > max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("Attachment exceeds maximum size of {max_bytes} bytes"),
            ));
        }
        let filename = canonical_file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment")
            .to_string();
        let content_type = guess_mime_type(&filename);
        self.attachments
            .push(Attachment::new(filename, content_type, data));
        Ok(self)
    }
}

/// Trait defining `Mailable` behavior for mail.
#[async_trait]
pub trait Mailable: Send + Sync {
    async fn envelope(&self) -> Result<Message>;
}

#[async_trait]
impl Mailable for Message {
    async fn envelope(&self) -> Result<Self> {
        Ok(self.clone())
    }
}

/// Trait defining `Mailer` behavior for mail.
#[async_trait]
pub trait Mailer: Send + Sync {
    async fn send(&self, message: Message) -> Result<()>;
}

pub mod fake;
pub use fake::MailFake;
pub mod template;
pub use template::MailTemplate;

/// `Mail` type for mail.
#[derive(Clone)]
pub struct Mail {
    mailer: Arc<dyn Mailer>,
}

impl Mail {
    pub fn new(mailer: Arc<dyn Mailer>) -> Self {
        Self { mailer }
    }

    pub fn fake() -> (Self, MailFake) {
        let fake = MailFake::new();
        let mail = Self::new(fake.mailer());
        (mail, fake)
    }

    pub fn log() -> Self {
        Self::new(Arc::new(LogMailer))
    }

    pub fn memory(store: Arc<MemoryMailer>) -> Self {
        Self::new(store)
    }

    pub fn in_memory() -> Self {
        Self::memory(MemoryMailer::new())
    }

    pub fn to(&self, addr: impl Into<String>) -> PendingMail<'_> {
        PendingMail {
            mail: self,
            message: Message::to(addr),
        }
    }

    pub async fn send<M: Mailable>(&self, mailable: M) -> Result<()> {
        let msg = mailable.envelope().await?;
        self.mailer.send(msg).await
    }

    pub async fn raw(&self, message: Message) -> Result<()> {
        self.mailer.send(message).await
    }

    #[cfg(feature = "mail-queue")]
    pub async fn send_queued<M: Mailable>(
        &self,
        queue: &dyn crate::queue::Queue,
        mailable: M,
    ) -> Result<()> {
        let msg = mailable.envelope().await?;
        let job = SendQueuedMailJob { message: msg };
        queue.push(Box::new(job)).await
    }
}

/// `PendingMail` type for mail.
pub struct PendingMail<'a> {
    mail: &'a Mail,
    message: Message,
}

impl PendingMail<'_> {
    pub fn and_to(mut self, addr: impl Into<String>) -> Self {
        self.message = self.message.and_to(addr);
        self
    }

    pub fn cc(mut self, addr: impl Into<String>) -> Self {
        self.message = self.message.cc(addr);
        self
    }

    pub fn bcc(mut self, addr: impl Into<String>) -> Self {
        self.message = self.message.bcc(addr);
        self
    }

    pub fn from(mut self, addr: impl Into<String>) -> Self {
        self.message = self.message.from(addr);
        self
    }

    pub fn reply_to(mut self, addr: impl Into<String>) -> Self {
        self.message = self.message.reply_to(addr);
        self
    }

    pub fn subject(mut self, subject: impl Into<String>) -> Self {
        self.message = self.message.subject(subject);
        self
    }

    pub fn text(mut self, body: impl Into<String>) -> Self {
        self.message = self.message.body(body);
        self
    }

    pub fn html(mut self, body: impl Into<String>) -> Self {
        self.message = self.message.html(body);
        self
    }

    pub fn attach(
        mut self,
        filename: impl Into<String>,
        content_type: impl Into<String>,
        data: Vec<u8>,
    ) -> Self {
        self.message = self.message.attach(filename, content_type, data);
        self
    }

    pub async fn send(self) -> Result<()> {
        self.mail.raw(self.message).await
    }

    #[cfg(feature = "mail-queue")]
    pub async fn queue(self, queue: &dyn crate::queue::Queue) -> Result<()> {
        self.mail.send_queued(queue, self.message).await
    }
}

#[cfg(feature = "mail-queue")]
static QUEUED_MAILER: std::sync::RwLock<Option<Mail>> = std::sync::RwLock::new(None);

/// `SendQueuedMailJob` type for mail.
#[cfg(feature = "mail-queue")]
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SendQueuedMailJob {
    pub message: Message,
}

#[cfg(feature = "mail-queue")]
#[async_trait]
impl crate::queue::Job for SendQueuedMailJob {
    async fn handle(&self) -> Result<()> {
        tracing::info!(
            to = ?self.message.to,
            subject = %self.message.subject,
            "processing background queued mail job"
        );
        let mailer = {
            let guard = QUEUED_MAILER
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.clone()
        };
        if let Some(mailer) = mailer {
            mailer.raw(self.message.clone()).await?;
            Ok(())
        } else {
            tracing::error!(
                to = ?self.message.to,
                subject = %self.message.subject,
                "SendQueuedMailJob executed directly but no global Mailer instance registered"
            );
            Err(syathir_core::SyathirError::Config(
                "No global Mailer registered for SendQueuedMailJob — call register_mail_jobs() at startup".into(),
            ))
        }
    }

    fn job_name(&self) -> &str {
        "send_queued_mail"
    }

    fn serialize_payload(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| {
            syathir_core::SyathirError::Internal(format!(
                "Failed to serialize SendQueuedMailJob: {e}"
            ))
        })
    }
}

#[cfg(feature = "mail-queue")]
pub fn register_mail_jobs(registry: &crate::queue::JobRegistry, mail: Mail) {
    {
        let mut guard = QUEUED_MAILER
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(mail.clone());
    }
    registry.register("send_queued_mail", move |payload: String| {
        let mail = mail.clone();
        async move {
            let job: SendQueuedMailJob = serde_json::from_str(&payload).map_err(|e| {
                syathir_core::SyathirError::Internal(format!(
                    "Invalid SendQueuedMailJob payload: {e}"
                ))
            })?;
            mail.raw(job.message).await
        }
    });
}

/// `LogMailer` type for mail.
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

/// `MemoryMailer` type for mail.
#[derive(Default)]
pub struct MemoryMailer {
    messages: RwLock<Vec<Message>>,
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

/// Configuration options for `SmtpConfig` in mail.
#[derive(Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    pub from_address: Option<String>,
    pub from_name: Option<String>,
    pub starttls: bool,
}

impl std::fmt::Debug for SmtpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("from_address", &self.from_address)
            .field("from_name", &self.from_name)
            .field("starttls", &self.starttls)
            .finish()
    }
}

impl SmtpConfig {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            username: None,
            password: None,
            from_address: None,
            from_name: None,
            starttls: true,
        }
    }

    pub fn with_credentials(
        mut self,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        self.username = Some(username.into());
        self.password = Some(password.into());
        self
    }

    pub fn from_address(mut self, addr: impl Into<String>) -> Self {
        self.from_address = Some(addr.into());
        self
    }

    pub fn from_name(mut self, name: impl Into<String>) -> Self {
        self.from_name = Some(name.into());
        self
    }

    pub fn starttls(mut self, enabled: bool) -> Self {
        self.starttls = enabled;
        self
    }

    pub fn try_from_env() -> Result<Self> {
        let host = std::env::var("SMTP_HOST").map_err(|_| {
            syathir_core::SyathirError::Config(
                "SMTP_HOST environment variable is required for SMTP mailer".into(),
            )
        })?;
        let port = syathir_core::env_parse("SMTP_PORT", 587)?;
        let mut cfg = Self::new(host, port);
        let user = std::env::var("SMTP_USERNAME")
            .ok()
            .filter(|s| !s.is_empty());
        let pass = std::env::var("SMTP_PASSWORD")
            .ok()
            .filter(|s| !s.is_empty());
        match (user, pass) {
            (Some(u), Some(p)) => {
                cfg = cfg.with_credentials(u, p);
            }
            (Some(_), None) | (None, Some(_)) => {
                return Err(syathir_core::SyathirError::Config(
                    "Both SMTP_USERNAME and SMTP_PASSWORD must be set together for SMTP authentication".into(),
                ));
            }
            (None, None) => {}
        }
        if let Ok(from) = std::env::var("SMTP_FROM").or_else(|_| std::env::var("MAIL_FROM_ADDRESS"))
        {
            if !from.trim().is_empty() {
                cfg = cfg.from_address(from);
            }
        }
        if let Ok(from_name) = std::env::var("MAIL_FROM_NAME") {
            if !from_name.trim().is_empty() {
                cfg = cfg.from_name(from_name);
            }
        }
        let starttls = syathir_core::env_bool("SMTP_STARTTLS", true);
        cfg = cfg.starttls(starttls);
        Ok(cfg)
    }
}

impl Mail {
    #[cfg(feature = "smtp")]
    pub fn smtp(config: SmtpConfig) -> Self {
        Self::new(Arc::new(SmtpMailer::new(config)))
    }

    pub fn from_config(config: &syathir_core::config::MailConfig) -> Result<Self> {
        match config.driver.trim().to_ascii_lowercase().as_str() {
            "log" | "" => Ok(Self::log()),
            "memory" | "array" => Ok(Self::memory(MemoryMailer::new())),
            #[cfg(feature = "smtp")]
            "smtp" => {
                let mut smtp_cfg = SmtpConfig::try_from_env()?;
                if !config.from_address.trim().is_empty() {
                    smtp_cfg = smtp_cfg.from_address(config.from_address.clone());
                }
                if !config.from_name.trim().is_empty() {
                    smtp_cfg = smtp_cfg.from_name(config.from_name.clone());
                }
                Ok(Self::smtp(smtp_cfg))
            }
            #[cfg(not(feature = "smtp"))]
            "smtp" => Err(syathir_core::SyathirError::Config(
                "MAIL_DRIVER is set to 'smtp', but the 'smtp' Cargo feature is not enabled on syathir / syathir-mail".into(),
            )),
            #[cfg(any(feature = "http-mail", feature = "http-client"))]
            driver @ ("resend" | "postmark" | "mailgun" | "http") => {
                let api_key = syathir_core::env_required("MAIL_API_KEY")?;
                let from_addr = if !config.from_address.trim().is_empty() {
                    config.from_address.clone()
                } else {
                    syathir_core::env_required("MAIL_FROM_ADDRESS")?
                };
                let from_name = if !config.from_name.trim().is_empty() {
                    Some(config.from_name.clone())
                } else {
                    std::env::var("MAIL_FROM_NAME")
                        .ok()
                        .filter(|s| !s.trim().is_empty())
                };
                let from = match from_name {
                    Some(ref name) if !from_addr.contains('<') => {
                        let clean_name = sanitize_header(name);
                        let clean_addr = sanitize_email_address(&from_addr);
                        if !clean_name.is_empty() {
                            format_rfc5322_mailbox(&clean_name, &clean_addr)
                        } else {
                            clean_addr
                        }
                    }
                    _ => from_addr,
                };
                let mailer = match driver {
                    "resend" => crate::mail::http_driver::HttpMailer::resend(api_key, from)?,
                    "postmark" => crate::mail::http_driver::HttpMailer::postmark(api_key, from)?,
                    "mailgun" => {
                        let domain = syathir_core::env_required("MAILGUN_DOMAIN")?;
                        crate::mail::http_driver::HttpMailer::mailgun(domain, api_key, from)?
                    }
                    _ => {
                        let endpoint = syathir_core::env_required("MAIL_HTTP_ENDPOINT")?;
                        crate::mail::http_driver::HttpMailer::custom(endpoint, api_key, from)?
                    }
                };
                Ok(Self::new(Arc::new(mailer)))
            }
            #[cfg(not(any(feature = "http-mail", feature = "http-client")))]
            driver @ ("resend" | "postmark" | "mailgun" | "http") => Err(syathir_core::SyathirError::Config(format!(
                "MAIL_DRIVER is set to '{driver}', but neither `http-mail` nor `http-client` feature is enabled"
            ))),
            other => Err(syathir_core::SyathirError::Config(format!(
                "Unknown mail driver '{other}'. Supported drivers are 'log', 'memory', 'smtp', 'resend', 'postmark', 'mailgun', and 'http'."
            ))),
        }
    }
}

/// `SmtpMailer` type for mail.
#[cfg(feature = "smtp")]
pub struct SmtpMailer {
    config: SmtpConfig,
    transport: tokio::sync::OnceCell<lettre::AsyncSmtpTransport<lettre::Tokio1Executor>>,
}

#[cfg(feature = "smtp")]
impl SmtpMailer {
    pub fn new(config: SmtpConfig) -> Self {
        Self {
            config,
            transport: tokio::sync::OnceCell::new(),
        }
    }

    async fn get_transport(&self) -> Result<&lettre::AsyncSmtpTransport<lettre::Tokio1Executor>> {
        use lettre::transport::smtp::authentication::Credentials;
        use lettre::{AsyncSmtpTransport, Tokio1Executor};
        use syathir_core::SyathirError;

        self.transport
            .get_or_try_init(|| async {
                let mut transport_builder = if self.config.starttls {
                    AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&self.config.host)
                        .map_err(|e| {
                            SyathirError::Config(format!("Failed to configure STARTTLS relay: {e}"))
                        })?
                        .port(self.config.port)
                } else {
                    if syathir_core::is_production_like()
                        && !syathir_core::env_bool("SMTP_ALLOW_INSECURE_PLAINTEXT", false)
                    {
                        return Err(SyathirError::Config(
                            "SMTP_STARTTLS=false is rejected in production/staging; enable STARTTLS or set SMTP_ALLOW_INSECURE_PLAINTEXT=true explicitly".into(),
                        ));
                    }
                    AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&self.config.host)
                        .port(self.config.port)
                };

                if let (Some(user), Some(pass)) = (&self.config.username, &self.config.password) {
                    transport_builder =
                        transport_builder.credentials(Credentials::new(user.clone(), pass.clone()));
                }

                let timeout_secs = syathir_core::env_parse("MAIL_SMTP_TIMEOUT_SECS", 15u64)
                    .unwrap_or(15)
                    .max(1);
                transport_builder =
                    transport_builder.timeout(Some(std::time::Duration::from_secs(timeout_secs)));

                Ok(transport_builder.build())
            })
            .await
    }
}

#[cfg(any(feature = "http-mail", feature = "http-client"))]
fn format_rfc5322_mailbox(clean_name: &str, addr: &str) -> String {
    let needs_quoting = clean_name.chars().any(|c| {
        matches!(
            c,
            '.' | ',' | '(' | ')' | '"' | ':' | ';' | '<' | '>' | '@' | '\\' | '[' | ']'
        )
    });
    if needs_quoting {
        let escaped = clean_name.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\" <{addr}>")
    } else {
        format!("{clean_name} <{addr}>")
    }
}

#[cfg(feature = "smtp")]
#[async_trait]
impl Mailer for SmtpMailer {
    async fn send(&self, message: Message) -> Result<()> {
        use lettre::message::{header::ContentType, Mailbox};
        use lettre::AsyncTransport;
        use syathir_core::SyathirError;

        let message = message.sanitized();

        let from_mailbox: Mailbox = match &message.from {
            Some(explicit_from) => explicit_from.parse().map_err(|e| {
                SyathirError::Validation(format!("Invalid 'from' address '{explicit_from}': {e}"))
            })?,
            None => {
                let raw_addr = self.config.from_address.as_ref().ok_or_else(|| {
                    SyathirError::Config(
                        "Missing sender email address: configure MAIL_FROM_ADDRESS or set 'from' on Message".into(),
                    )
                })?;
                let addr = sanitize_email_address(raw_addr);
                if let Some(ref name) = self.config.from_name {
                    let clean_name = sanitize_header(name);
                    if !clean_name.is_empty() && !addr.contains('<') {
                        let parsed_addr: lettre::Address = addr.parse().map_err(|e| {
                            SyathirError::Validation(format!(
                                "Invalid 'from' address '{addr}': {e}"
                            ))
                        })?;
                        Mailbox::new(Some(clean_name), parsed_addr)
                    } else {
                        addr.parse().map_err(|e| {
                            SyathirError::Validation(format!(
                                "Invalid 'from' address '{addr}': {e}"
                            ))
                        })?
                    }
                } else {
                    addr.parse().map_err(|e| {
                        SyathirError::Validation(format!("Invalid 'from' address '{addr}': {e}"))
                    })?
                }
            }
        };

        let mut builder = lettre::Message::builder()
            .from(from_mailbox)
            .subject(&message.subject);

        for to in &message.to {
            let mailbox: Mailbox = to.parse().map_err(|e| {
                SyathirError::Validation(format!("Invalid 'to' address '{to}': {e}"))
            })?;
            builder = builder.to(mailbox);
        }

        for cc in &message.cc {
            let mailbox: Mailbox = cc.parse().map_err(|e| {
                SyathirError::Validation(format!("Invalid 'cc' address '{cc}': {e}"))
            })?;
            builder = builder.cc(mailbox);
        }

        for bcc in &message.bcc {
            let mailbox: Mailbox = bcc.parse().map_err(|e| {
                SyathirError::Validation(format!("Invalid 'bcc' address '{bcc}': {e}"))
            })?;
            builder = builder.bcc(mailbox);
        }

        if let Some(ref reply_to) = message.reply_to {
            let mailbox: Mailbox = reply_to.parse().map_err(|e| {
                SyathirError::Validation(format!("Invalid 'reply_to' address '{reply_to}': {e}"))
            })?;
            builder = builder.reply_to(mailbox);
        }

        let email = if message.attachments.is_empty() {
            if message.html {
                builder.header(ContentType::TEXT_HTML).body(message.body)
            } else {
                builder.header(ContentType::TEXT_PLAIN).body(message.body)
            }
        } else {
            use lettre::message::{Attachment as LettreAttachment, MultiPart, SinglePart};
            let text_part = if message.html {
                SinglePart::html(message.body)
            } else {
                SinglePart::plain(message.body)
            };
            let mut multipart = MultiPart::mixed().singlepart(text_part);
            for att in &message.attachments {
                let ct = att.content_type.parse().unwrap_or(ContentType::TEXT_PLAIN);
                let lettre_att =
                    LettreAttachment::new(att.filename.clone()).body(att.data.clone(), ct);
                multipart = multipart.singlepart(lettre_att);
            }
            builder.multipart(multipart)
        }
        .map_err(|e| SyathirError::Validation(format!("Failed to build email message: {e}")))?;

        let transport = self.get_transport().await?;
        transport
            .send(email)
            .await
            .map_err(|e| SyathirError::Internal(format!("SMTP transport send error: {e}")))?;

        Ok(())
    }
}

#[cfg(feature = "http")]
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for Mail {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts.extensions.get::<Self>().cloned().ok_or((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Mail extension missing — call app.with_mail(mail)",
        ))
    }
}

#[cfg(test)]
mod tests;
