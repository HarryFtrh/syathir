//! HTTP-based Mail Driver (`HttpMailer`) for cloud environments where SMTP ports (25/587) are blocked.
//!
//! Supports **Resend**, **Postmark**, **Mailgun**, and custom JSON webhook endpoints over HTTPS.

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{json, Value};
use syathir_core::{Result, SyathirError};

use crate::mail::{Mailer, Message};

/// Supported transactional HTTP email providers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpMailProvider {
    /// Resend (`POST https://api.resend.com/emails`)
    Resend,
    /// Postmark (`POST https://api.postmarkapp.com/email`)
    Postmark,
    /// Mailgun (`POST https://api.mailgun.net/v3/{domain}/messages`)
    Mailgun { domain: String },
    /// Custom JSON endpoint (`POST <endpoint>` with `Authorization: Bearer <token>`)
    Custom { endpoint: String },
}

/// Transactional HTTP email driver implementing [`Mailer`].
#[derive(Clone)]
pub struct HttpMailer {
    provider: HttpMailProvider,
    api_key: String,
    default_from: String,
    endpoint_override: Option<String>,
    client: reqwest::Client,
}

impl HttpMailer {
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
        let from = default_from.into();
        if from.trim().is_empty() {
            return Err(SyathirError::Config(
                "HttpMailer default_from address cannot be empty".into(),
            ));
        }
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .map_err(|e| SyathirError::Internal(format!("HttpMailer client init failed: {e}")))?;

        Ok(Self {
            provider,
            api_key: key,
            default_from: from,
            endpoint_override: None,
            client,
        })
    }

    /// Create an [`HttpMailer`] backed by **Resend**.
    pub fn resend(api_key: impl Into<String>, default_from: impl Into<String>) -> Result<Self> {
        Self::build(HttpMailProvider::Resend, api_key, default_from)
    }

    /// Create an [`HttpMailer`] backed by **Postmark**.
    pub fn postmark(
        server_token: impl Into<String>,
        default_from: impl Into<String>,
    ) -> Result<Self> {
        Self::build(HttpMailProvider::Postmark, server_token, default_from)
    }

    /// Create an [`HttpMailer`] backed by **Mailgun**.
    pub fn mailgun(
        domain: impl Into<String>,
        api_key: impl Into<String>,
        default_from: impl Into<String>,
    ) -> Result<Self> {
        let dom = domain.into();
        if dom.trim().is_empty() {
            return Err(SyathirError::Config(
                "Mailgun domain cannot be empty".into(),
            ));
        }
        Self::build(HttpMailProvider::Mailgun { domain: dom }, api_key, default_from)
    }

    /// Create an [`HttpMailer`] posting standard JSON payloads to a custom HTTPS endpoint.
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

    /// Override the provider API endpoint URL (useful for EU regions or local mock servers).
    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint_override = Some(endpoint.into());
        self
    }

    /// Resolved target URL for this mailer.
    pub fn endpoint(&self) -> String {
        if let Some(ref ov) = self.endpoint_override {
            return ov.clone();
        }
        match &self.provider {
            HttpMailProvider::Resend => "https://api.resend.com/emails".to_string(),
            HttpMailProvider::Postmark => "https://api.postmarkapp.com/email".to_string(),
            HttpMailProvider::Mailgun { domain } => {
                format!("https://api.mailgun.net/v3/{domain}/messages")
            }
            HttpMailProvider::Custom { endpoint } => endpoint.clone(),
        }
    }

    /// Build the provider-specific JSON payload for `msg`.
    pub fn build_payload(&self, msg: &Message) -> Value {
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
                body
            }
        }
    }
}

#[async_trait]
impl Mailer for HttpMailer {
    async fn send(&self, msg: Message) -> Result<()> {
        if msg.to.is_empty() {
            return Err(SyathirError::Validation(
                "Email message must have at least one recipient".into(),
            ));
        }
        let url = self.endpoint();
        let req = match &self.provider {
            HttpMailProvider::Resend | HttpMailProvider::Custom { .. } => self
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
                let mut form: Vec<(&str, String)> = vec![
                    ("from", from.to_string()),
                    ("to", msg.to.join(", ")),
                    ("subject", msg.subject.clone()),
                ];
                if msg.html {
                    form.push(("html", msg.body.clone()));
                } else {
                    form.push(("text", msg.body.clone()));
                }
                if !msg.cc.is_empty() {
                    form.push(("cc", msg.cc.join(", ")));
                }
                if !msg.bcc.is_empty() {
                    form.push(("bcc", msg.bcc.join(", ")));
                }
                self.client
                    .post(&url)
                    .basic_auth("api", Some(&self.api_key))
                    .form(&form)
            }
        };

        let resp = req
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("HttpMailer request failed: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(SyathirError::Internal(format!(
                "HttpMailer provider returned HTTP {status}: {err_body}"
            )));
        }

        Ok(())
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
        assert_eq!(mg.endpoint(), "https://api.mailgun.net/v3/mg.example.com/messages");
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

        let mut mailer = HttpMailer::resend("re_live_secret", "noreply@veloratest.site")
            .unwrap()
            .with_endpoint(format!("http://{addr}/emails"));
        mailer.client = reqwest::Client::builder().no_proxy().build().unwrap();

        mailer
            .send(Message::to("harry@example.com").subject("Hello").body("World"))
            .await
            .unwrap();

        let captured = server.await.unwrap();
        assert!(captured.contains("POST /emails HTTP/1.1"));
        assert!(captured.to_ascii_lowercase().contains("authorization: bearer re_live_secret"));
        assert!(captured.contains("harry@example.com"));
    }
}
