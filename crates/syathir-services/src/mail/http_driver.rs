use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{json, Value};
use syathir_core::{Result, SyathirError};

use crate::mail::{sanitize_email_address, Mailer, Message};

fn validate_mailgun_domain(domain: &str) -> Result<String> {
    let trimmed = domain.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('.')
        || trimmed.ends_with('.')
        || trimmed.contains("..")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return Err(SyathirError::Config(
            "Invalid Mailgun domain: must contain only [A-Za-z0-9.-] without '/', '?', '#', '@', or '..'".into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Enumeration of `HttpMailProvider` variants for http driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpMailProvider {
    Resend,

    Postmark,

    Mailgun { domain: String },

    Custom { endpoint: String },
}

/// `HttpMailer` type for http driver.
#[derive(Clone)]
pub struct HttpMailer {
    provider: HttpMailProvider,
    api_key: String,
    default_from: String,
    endpoint_override: Option<String>,
    client: reqwest::Client,
    timeout: std::time::Duration,
    allow_private_ips: bool,
    max_retries: usize,
}

impl HttpMailer {
    fn build_client(
        timeout: std::time::Duration,
        allow_private_ips: bool,
    ) -> Result<reqwest::Client> {
        let mut builder = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none());
        if !allow_private_ips {
            builder = builder.dns_resolver(std::sync::Arc::new(crate::SafeOutboundDnsResolver));
        }
        builder
            .build()
            .map_err(|e| SyathirError::Internal(format!("HttpMailer client init failed: {e}")))
    }

    fn build(
        provider: HttpMailProvider,
        api_key: impl Into<String>,
        default_from: impl Into<String>,
    ) -> Result<Self> {
        let key = api_key.into();
        if key.trim().is_empty() {
            return Err(SyathirError::Config(
                "HttpMailer API key cannot be empty".into(),
            ));
        }
        let from = sanitize_email_address(&default_from.into());
        if from.is_empty() {
            return Err(SyathirError::Config(
                "HttpMailer default_from address cannot be empty".into(),
            ));
        }
        let timeout_secs = syathir_core::env_parse("MAIL_HTTP_TIMEOUT_SECS", 15u64)
            .unwrap_or(15)
            .max(1);
        let timeout = std::time::Duration::from_secs(timeout_secs);
        let client = Self::build_client(timeout, false)?;

        Ok(Self {
            provider,
            api_key: key,
            default_from: from,
            endpoint_override: None,
            client,
            timeout,
            allow_private_ips: false,
            max_retries: 3,
        })
    }

    pub fn allow_private_ips(mut self, allow: bool) -> Self {
        self.allow_private_ips = allow;
        if let Ok(client) = Self::build_client(self.timeout, allow) {
            self.client = client;
        }
        self
    }

    pub fn with_max_retries(mut self, max_retries: usize) -> Self {
        self.max_retries = max_retries.max(1);
        self
    }

    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.timeout = timeout;
        if let Ok(client) = Self::build_client(timeout, self.allow_private_ips) {
            self.client = client;
        }
        self
    }

    /// Replaces the underlying `reqwest::Client`.
    ///
    /// # Security
    /// Supplying a custom client bypasses the default SSRF-hardened DNS resolver and
    /// `redirect::Policy::none()`. Ensure the custom client enforces equivalent protections
    /// when `allow_private_ips` is `false`.
    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        if !self.allow_private_ips {
            tracing::warn!(
                "HttpMailer::with_client replaces the default SSRF-hardened HTTP client while allow_private_ips is false; ensure your custom client disables redirects and blocks private/metadata IPs"
            );
        }
        self.client = client;
        self
    }

    pub fn resend(api_key: impl Into<String>, default_from: impl Into<String>) -> Result<Self> {
        Self::build(HttpMailProvider::Resend, api_key, default_from)
    }

    pub fn postmark(
        server_token: impl Into<String>,
        default_from: impl Into<String>,
    ) -> Result<Self> {
        Self::build(HttpMailProvider::Postmark, server_token, default_from)
    }

    pub fn mailgun(
        domain: impl Into<String>,
        api_key: impl Into<String>,
        default_from: impl Into<String>,
    ) -> Result<Self> {
        let dom = validate_mailgun_domain(&domain.into())?;
        Self::build(
            HttpMailProvider::Mailgun { domain: dom },
            api_key,
            default_from,
        )
    }

    pub fn custom(
        endpoint: impl Into<String>,
        bearer_token: impl Into<String>,
        default_from: impl Into<String>,
    ) -> Result<Self> {
        Self::build(
            HttpMailProvider::Custom {
                endpoint: endpoint.into(),
            },
            bearer_token,
            default_from,
        )
    }

    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint_override = Some(endpoint.into());
        self
    }

    pub fn endpoint(&self) -> String {
        if let Some(ref ov) = self.endpoint_override {
            return ov.clone();
        }
        match &self.provider {
            HttpMailProvider::Resend => {
                syathir_core::env_or("RESEND_API_URL", "https://api.resend.com/emails")
            }
            HttpMailProvider::Postmark => {
                syathir_core::env_or("POSTMARK_API_URL", "https://api.postmarkapp.com/email")
            }
            HttpMailProvider::Mailgun { domain } => {
                let base = syathir_core::env_or("MAILGUN_API_BASE", "https://api.mailgun.net/v3");
                format!("{}/{domain}/messages", base.trim_end_matches('/'))
            }
            HttpMailProvider::Custom { endpoint } => endpoint.clone(),
        }
    }

    pub fn build_payload(&self, msg: &Message) -> Value {
        let msg = msg.sanitized();
        let from = msg
            .from
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.default_from);

        match &self.provider {
            HttpMailProvider::Resend | HttpMailProvider::Custom { .. } => {
                let mut body = json!({
                    "from": from,
                    "to": msg.to,
                    "subject": msg.subject,
                });
                if msg.html {
                    body["html"] = json!(msg.body);
                } else {
                    body["text"] = json!(msg.body);
                }
                if !msg.cc.is_empty() {
                    body["cc"] = json!(msg.cc);
                }
                if !msg.bcc.is_empty() {
                    body["bcc"] = json!(msg.bcc);
                }
                if let Some(ref rt) = msg.reply_to {
                    body["reply_to"] = json!(rt);
                }
                if !msg.attachments.is_empty() {
                    let atts: Vec<Value> = msg
                        .attachments
                        .iter()
                        .map(|a| {
                            json!({
                                "filename": a.filename,
                                "content_type": a.content_type,
                                "content": base64::engine::general_purpose::STANDARD.encode(&a.data),
                            })
                        })
                        .collect();
                    body["attachments"] = Value::Array(atts);
                }
                body
            }
            HttpMailProvider::Postmark => {
                let mut body = json!({
                    "From": from,
                    "To": msg.to.join(", "),
                    "Subject": msg.subject,
                });
                if msg.html {
                    body["HtmlBody"] = json!(msg.body);
                } else {
                    body["TextBody"] = json!(msg.body);
                }
                if !msg.cc.is_empty() {
                    body["Cc"] = json!(msg.cc.join(", "));
                }
                if !msg.bcc.is_empty() {
                    body["Bcc"] = json!(msg.bcc.join(", "));
                }
                if let Some(ref rt) = msg.reply_to {
                    body["ReplyTo"] = json!(rt);
                }
                if !msg.attachments.is_empty() {
                    let atts: Vec<Value> = msg
                        .attachments
                        .iter()
                        .map(|a| {
                            json!({
                                "Name": a.filename,
                                "ContentType": a.content_type,
                                "Content": base64::engine::general_purpose::STANDARD.encode(&a.data),
                            })
                        })
                        .collect();
                    body["Attachments"] = Value::Array(atts);
                }
                body
            }
            HttpMailProvider::Mailgun { .. } => {
                let mut body = json!({
                    "from": from,
                    "to": msg.to.join(", "),
                    "subject": msg.subject,
                });
                if msg.html {
                    body["html"] = json!(msg.body);
                } else {
                    body["text"] = json!(msg.body);
                }
                if !msg.cc.is_empty() {
                    body["cc"] = json!(msg.cc.join(", "));
                }
                if !msg.bcc.is_empty() {
                    body["bcc"] = json!(msg.bcc.join(", "));
                }
                if let Some(ref rt) = msg.reply_to {
                    body["h:Reply-To"] = json!(rt);
                }
                body
            }
        }
    }
}

#[async_trait]
impl Mailer for HttpMailer {
    async fn send(&self, msg: Message) -> Result<()> {
        let msg = msg.sanitized();
        if msg.to.is_empty() {
            return Err(SyathirError::Validation(
                "Email message must have at least one recipient".into(),
            ));
        }
        let url = self.endpoint();
        if !self.allow_private_ips {
            syathir_core::proxy::validate_outbound_url(&url)?;
        }
        let idempotency_key = uuid::Uuid::new_v4().to_string();
        let max_attempts = self.max_retries.max(1);
        let mut last_err = String::new();

        for attempt in 1..=max_attempts {
            let req = match &self.provider {
                HttpMailProvider::Resend => self
                    .client
                    .post(&url)
                    .bearer_auth(&self.api_key)
                    .header("Idempotency-Key", &idempotency_key)
                    .json(&self.build_payload(&msg)),
                HttpMailProvider::Custom { .. } => self
                    .client
                    .post(&url)
                    .bearer_auth(&self.api_key)
                    .json(&self.build_payload(&msg)),
                HttpMailProvider::Postmark => self
                    .client
                    .post(&url)
                    .header("X-Postmark-Server-Token", &self.api_key)
                    .header("Accept", "application/json")
                    .json(&self.build_payload(&msg)),
                HttpMailProvider::Mailgun { .. } => {
                    let from = msg
                        .from
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&self.default_from);
                    let mut fields: Vec<(&str, String)> = vec![
                        ("from", from.to_string()),
                        ("to", msg.to.join(", ")),
                        ("subject", msg.subject.clone()),
                    ];
                    if msg.html {
                        fields.push(("html", msg.body.clone()));
                    } else {
                        fields.push(("text", msg.body.clone()));
                    }
                    if !msg.cc.is_empty() {
                        fields.push(("cc", msg.cc.join(", ")));
                    }
                    if !msg.bcc.is_empty() {
                        fields.push(("bcc", msg.bcc.join(", ")));
                    }
                    if let Some(ref rt) = msg.reply_to {
                        fields.push(("h:Reply-To", rt.clone()));
                    }
                    if msg.attachments.is_empty() {
                        self.client
                            .post(&url)
                            .basic_auth("api", Some(&self.api_key))
                            .form(&fields)
                    } else {
                        let boundary =
                            format!("----SyathirMailgun{}", uuid::Uuid::new_v4().simple());
                        let mut body = Vec::new();
                        for (k, v) in &fields {
                            body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
                            body.extend_from_slice(
                                format!("Content-Disposition: form-data; name=\"{k}\"\r\n\r\n")
                                    .as_bytes(),
                            );
                            body.extend_from_slice(v.as_bytes());
                            body.extend_from_slice(b"\r\n");
                        }
                        for att in &msg.attachments {
                            let safe_name = att.filename.replace(['"', '\r', '\n'], "_");
                            let safe_content_type = att.content_type.replace(['\r', '\n'], "");
                            body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
                            body.extend_from_slice(
                                format!(
                                    "Content-Disposition: form-data; name=\"attachment\"; filename=\"{safe_name}\"\r\nContent-Type: {safe_content_type}\r\n\r\n"
                                )
                                .as_bytes(),
                            );
                            body.extend_from_slice(&att.data);
                            body.extend_from_slice(b"\r\n");
                        }
                        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
                        self.client
                            .post(&url)
                            .basic_auth("api", Some(&self.api_key))
                            .header(
                                "Content-Type",
                                format!("multipart/form-data; boundary={boundary}"),
                            )
                            .body(body)
                    }
                }
            };

            match req.send().await {
                Ok(mut resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        return Ok(());
                    }
                    const MAX_ERR_BYTES: usize = 16 * 1024;
                    let mut err_buf = Vec::new();
                    while let Ok(Some(chunk)) = resp.chunk().await {
                        let remaining = MAX_ERR_BYTES.saturating_sub(err_buf.len());
                        if remaining == 0 {
                            break;
                        }
                        let take = chunk.len().min(remaining);
                        err_buf.extend_from_slice(&chunk[..take]);
                    }
                    let err_body = String::from_utf8_lossy(&err_buf);
                    let retryable = matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504);
                    last_err = format!("HttpMailer provider returned HTTP {status}: {err_body}");
                    if !retryable || attempt >= max_attempts {
                        return Err(SyathirError::Internal(last_err));
                    }
                }
                Err(e) => {
                    last_err = format!("HttpMailer request failed: {}", e.without_url());
                    if attempt >= max_attempts {
                        return Err(SyathirError::Internal(last_err));
                    }
                }
            }

            let backoff_ms = 150u64.saturating_mul(1u64 << (attempt - 1).min(5));
            tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
        }

        Err(SyathirError::Internal(last_err))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_config_and_builds_provider_payloads() {
        assert!(HttpMailer::resend("", "no-reply@example.com").is_err());
        assert!(HttpMailer::mailgun("", "key-123", "no-reply@example.com").is_err());

        let msg = Message::to("alice@example.com")
            .subject("Invoice #100")
            .html("<h1>Paid</h1>")
            .attach("inv.pdf", "application/pdf", b"PDF".to_vec());

        let resend = HttpMailer::resend("re_test_123", "billing@example.com").unwrap();
        let rp = resend.build_payload(&msg);
        assert_eq!(rp["from"], "billing@example.com");
        assert_eq!(rp["to"][0], "alice@example.com");
        assert_eq!(rp["html"], "<h1>Paid</h1>");
        assert_eq!(rp["attachments"][0]["filename"], "inv.pdf");

        let postmark = HttpMailer::postmark("pm_tok", "billing@example.com").unwrap();
        let pp = postmark.build_payload(&msg);
        assert_eq!(pp["From"], "billing@example.com");
        assert_eq!(pp["To"], "alice@example.com");
        assert_eq!(pp["HtmlBody"], "<h1>Paid</h1>");
        assert_eq!(pp["Attachments"][0]["Name"], "inv.pdf");

        let mg = HttpMailer::mailgun("mg.example.com", "mg_key", "billing@example.com").unwrap();
        assert_eq!(
            mg.endpoint(),
            "https://api.mailgun.net/v3/mg.example.com/messages"
        );
    }

    #[tokio::test]
    async fn http_mailer_sends_over_http_to_local_mock_server() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 15\r\n\r\n{\"id\":\"em_123\"}";
            sock.write_all(resp.as_bytes()).await.unwrap();
            req
        });

        let mut mailer = HttpMailer::resend("re_live_secret", "noreply@example.com")
            .unwrap()
            .allow_private_ips(true)
            .with_endpoint(format!("http://{addr}/emails"));
        mailer.client = reqwest::Client::builder().no_proxy().build().unwrap();

        mailer
            .send(
                Message::to("alice@example.com")
                    .subject("Hello")
                    .body("World"),
            )
            .await
            .unwrap();

        let captured = server.await.unwrap();
        assert!(captured.contains("POST /emails HTTP/1.1"));
        assert!(captured
            .to_ascii_lowercase()
            .contains("authorization: bearer re_live_secret"));
        assert!(captured.contains("alice@example.com"));
    }

    #[test]
    fn validates_mailgun_domain_and_resanitizes_deserialized_message() {
        for bad in [
            "",
            "   ",
            "mg.example.com/evil",
            "mg.example.com?foo=bar",
            "mg.example.com#frag",
            "user@mg.example.com",
            "mg..example.com",
            ".mg.example.com",
            "mg.example.com.",
        ] {
            assert!(
                HttpMailer::mailgun(bad, "key-123", "no-reply@example.com").is_err(),
                "expected Mailgun domain '{bad}' to be rejected"
            );
        }

        let raw_json = r#"{
            "to": ["victim@a.com, attacker@b.com\r\n"],
            "cc": ["cc@a.com, evil@b.com"],
            "bcc": [],
            "from": "sender@a.com\r\n, evil@b.com",
            "reply_to": null,
            "subject": "Hello\r\nX-Evil: 1",
            "body": "Body",
            "html": false,
            "attachments": []
        }"#;
        let msg: Message = serde_json::from_str(raw_json).unwrap();
        let postmark = HttpMailer::postmark("pm_tok", "billing@example.com").unwrap();
        let pp = postmark.build_payload(&msg);
        assert!(!pp["To"].as_str().unwrap().contains(','));
        assert!(!pp["To"].as_str().unwrap().contains('\r'));
        assert!(!pp["Cc"].as_str().unwrap().contains(','));
        assert!(!pp["From"].as_str().unwrap().contains(','));
        assert!(!pp["Subject"].as_str().unwrap().contains('\r'));
    }

    #[tokio::test]
    async fn http_mailer_blocks_private_and_loopback_endpoints_by_default() {
        let mailer = HttpMailer::custom(
            "http://127.0.0.1:8080/emails",
            "tok_secret",
            "noreply@example.com",
        )
        .unwrap();
        let err = mailer
            .send(Message::to("alice@example.com").subject("Hi").body("Body"))
            .await
            .unwrap_err();
        assert!(matches!(err, SyathirError::Validation(_)));

        let metadata_mailer = HttpMailer::custom(
            "http://169.254.169.254/latest/meta-data/",
            "tok_secret",
            "noreply@example.com",
        )
        .unwrap();
        let err2 = metadata_mailer
            .send(Message::to("alice@example.com").subject("Hi").body("Body"))
            .await
            .unwrap_err();
        assert!(matches!(err2, SyathirError::Validation(_)));
    }
}
