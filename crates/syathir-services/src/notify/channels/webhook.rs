use super::*;

/// Trait defining `WebhookChannel` behavior for webhook.
#[async_trait]
pub trait WebhookChannel: Send + Sync {
    async fn send(&self, webhook_url: &str, payload: Value) -> Result<()>;
}

/// Trait defining `CustomChannel` behavior for webhook.
#[async_trait]
pub trait CustomChannel: Send + Sync {
    async fn send(&self, notifiable: &dyn Notifiable, payload: Value) -> Result<()>;
}

/// `MemoryWebhookChannel` type for webhook.
#[derive(Default)]
pub struct MemoryWebhookChannel {
    pub sent: RwLock<Vec<(String, Value)>>,
}

impl MemoryWebhookChannel {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub async fn all(&self) -> Vec<(String, Value)> {
        self.sent.read().await.clone()
    }
}

#[async_trait]
impl WebhookChannel for MemoryWebhookChannel {
    async fn send(&self, webhook_url: &str, payload: Value) -> Result<()> {
        const MAX_MEMORY_WEBHOOKS: usize = 10_000;
        let mut sent = self.sent.write().await;
        if sent.len() >= MAX_MEMORY_WEBHOOKS {
            let overflow = sent.len() + 1 - MAX_MEMORY_WEBHOOKS;
            sent.drain(0..overflow);
        }
        sent.push((webhook_url.to_string(), payload));
        Ok(())
    }
}

/// `LogWebhookChannel` type for webhook.
pub struct LogWebhookChannel;

#[async_trait]
impl WebhookChannel for LogWebhookChannel {
    async fn send(&self, webhook_url: &str, payload: Value) -> Result<()> {
        tracing::info!(
            url = %webhook_url,
            payload = %payload,
            "webhook notification dispatched (log channel)"
        );
        Ok(())
    }
}

/// Response or result type `WebhookDeliveryResult` for webhook.
#[cfg(feature = "http-client")]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WebhookDeliveryResult {
    pub webhook_id: String,
    pub status: u16,
    pub attempts: usize,
    pub latency_ms: u64,
}

#[cfg(feature = "http-client")]
pub(super) fn sign_outgoing_standard_webhook(
    secrets: &[String],
    msg_id: &str,
    timestamp: u64,
    payload: &[u8],
) -> Result<String> {
    use base64::Engine;
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;

    let mut parts = Vec::with_capacity(secrets.len());
    for secret in secrets {
        let raw = secret.trim();
        let key_bytes = if let Some(rest) = raw.strip_prefix("whsec_") {
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(rest)
                .map_err(|e| {
                    SyathirError::Validation(format!(
                        "Invalid base64 encoding in whsec_ webhook secret: {e}"
                    ))
                })?;
            if decoded.is_empty() {
                return Err(SyathirError::Validation(
                    "Decoded whsec_ webhook secret must not be empty".into(),
                ));
            }
            decoded
        } else {
            raw.as_bytes().to_vec()
        };
        let mut mac = Hmac::<Sha256>::new_from_slice(&key_bytes).map_err(|e| {
            SyathirError::Validation(format!("Invalid webhook signing secret: {e}"))
        })?;
        mac.update(msg_id.as_bytes());
        mac.update(b".");
        mac.update(timestamp.to_string().as_bytes());
        mac.update(b".");
        mac.update(payload);
        let sig = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
        parts.push(format!("v1,{sig}"));
    }
    Ok(parts.join(" "))
}

/// `HttpWebhookChannel` type for webhook.
#[cfg(feature = "http-client")]
#[derive(Clone)]
pub struct HttpWebhookChannel {
    client: std::result::Result<reqwest::Client, String>,
    timeout: std::time::Duration,
    allow_private_ips: bool,
    signing_secrets: Vec<String>,
    max_retries: usize,
    headers: Vec<(String, String)>,
}

#[cfg(feature = "http-client")]
impl HttpWebhookChannel {
    pub(super) fn build_client(
        timeout: std::time::Duration,
        allow_private_ips: bool,
    ) -> std::result::Result<reqwest::Client, String> {
        let mut builder = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none());
        if !allow_private_ips {
            builder = builder.dns_resolver(std::sync::Arc::new(crate::SafeOutboundDnsResolver));
        }
        builder
            .build()
            .map_err(|e| format!("failed to build SSRF-hardened HttpWebhookChannel client: {e}"))
    }

    pub fn new() -> Self {
        let timeout = std::time::Duration::from_secs(10);
        Self {
            client: Self::build_client(timeout, false),
            timeout,
            allow_private_ips: false,
            signing_secrets: Vec::new(),
            max_retries: 3,
            headers: Vec::new(),
        }
    }

    /// Creates a channel using a caller-supplied `reqwest::Client`.
    ///
    /// # Security
    /// Supplying a custom client bypasses the default SSRF-hardened DNS resolver and
    /// `redirect::Policy::none()`. Ensure the custom client enforces equivalent protections
    /// unless private IPs are intentionally allowed.
    pub fn with_client(client: reqwest::Client) -> Self {
        tracing::warn!(
            "HttpWebhookChannel::with_client bypasses the default SSRF-hardened HTTP client while allow_private_ips is false; ensure your custom client disables redirects and blocks private/metadata IPs"
        );
        Self {
            client: Ok(client),
            timeout: std::time::Duration::from_secs(10),
            allow_private_ips: false,
            signing_secrets: Vec::new(),
            max_retries: 3,
            headers: Vec::new(),
        }
    }

    pub fn with_timeout(timeout: std::time::Duration) -> Self {
        Self {
            client: Self::build_client(timeout, false),
            timeout,
            allow_private_ips: false,
            signing_secrets: Vec::new(),
            max_retries: 3,
            headers: Vec::new(),
        }
    }

    pub fn allow_private_ips(mut self, allow: bool) -> Self {
        self.allow_private_ips = allow;
        self.client = Self::build_client(self.timeout, allow);
        self
    }

    /// Sign outgoing requests using Standard Webhooks (`webhook-id`, `webhook-timestamp`,
    /// `webhook-signature`). Call multiple times or use `with_signing_secrets` for dual-key rotation.
    pub fn with_signing_secret(mut self, secret: impl Into<String>) -> Self {
        let s = secret.into();
        if !s.trim().is_empty() {
            self.signing_secrets.push(s);
        }
        self
    }

    pub fn with_signing_secrets(mut self, secrets: Vec<String>) -> Self {
        self.signing_secrets = secrets
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect();
        self
    }

    pub fn with_max_retries(mut self, max_retries: usize) -> Self {
        self.max_retries = max_retries.max(1);
        self
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Deliver a JSON webhook payload with optional Standard Webhooks signing, custom headers,
    /// and exponential-backoff retries on transient `429`/`5xx`/network errors.
    pub async fn deliver(
        &self,
        webhook_url: &str,
        payload: &Value,
        event_type: Option<&str>,
    ) -> Result<WebhookDeliveryResult> {
        if !self.allow_private_ips {
            syathir_core::proxy::validate_outbound_url(webhook_url)?;
        }

        let body_bytes = serde_json::to_vec(payload)
            .map_err(|e| SyathirError::Validation(format!("Webhook JSON encode failed: {e}")))?;
        let webhook_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let signature = if !self.signing_secrets.is_empty() {
            Some(sign_outgoing_standard_webhook(
                &self.signing_secrets,
                &webhook_id,
                ts,
                &body_bytes,
            )?)
        } else {
            None
        };

        let client = self
            .client
            .as_ref()
            .map_err(|e| SyathirError::Config(e.clone()))?;

        let started = std::time::Instant::now();
        let max_attempts = self.max_retries.max(1);
        let mut last_err = String::new();

        for attempt in 1..=max_attempts {
            let mut req = client
                .post(webhook_url)
                .header("Content-Type", "application/json")
                .header("webhook-id", &webhook_id)
                .header("webhook-timestamp", ts.to_string());
            if let Some(ref sig) = signature {
                req = req.header("webhook-signature", sig);
            }
            if let Some(ev) = event_type {
                req = req.header("webhook-event", ev);
            }
            for (k, v) in &self.headers {
                req = req.header(k.as_str(), v.as_str());
            }

            match req.body(body_bytes.clone()).send().await {
                Ok(mut resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        return Ok(WebhookDeliveryResult {
                            webhook_id,
                            status: status.as_u16(),
                            attempts: attempt,
                            latency_ms: started.elapsed().as_millis() as u64,
                        });
                    }
                    const MAX_ERR_BODY: usize = 16 * 1024;
                    let mut err_buf = Vec::new();
                    while let Ok(Some(chunk)) = resp.chunk().await {
                        let remaining = MAX_ERR_BODY.saturating_sub(err_buf.len());
                        if remaining == 0 {
                            break;
                        }
                        err_buf.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
                    }
                    let err_body = String::from_utf8_lossy(&err_buf).into_owned();
                    let retryable = matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504);
                    last_err = format!("Webhook endpoint returned HTTP {status}: {err_body}");
                    if !retryable || attempt >= max_attempts {
                        return Err(SyathirError::Internal(last_err));
                    }
                }
                Err(e) => {
                    last_err = format!("Webhook HTTP request failed: {}", e.without_url());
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

    pub fn slack(text: impl Into<String>) -> Value {
        serde_json::json!({ "text": text.into() })
    }

    pub fn discord(content: impl Into<String>) -> Value {
        let text = content.into();
        let clamped: String = text.chars().take(2000).collect();
        serde_json::json!({ "content": clamped })
    }
}

#[cfg(feature = "http-client")]
impl Default for HttpWebhookChannel {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "http-client")]
#[async_trait]
impl WebhookChannel for HttpWebhookChannel {
    async fn send(&self, webhook_url: &str, payload: Value) -> Result<()> {
        self.deliver(webhook_url, &payload, None).await?;
        Ok(())
    }
}
