use super::*;

/// `TelegramChannel` type for messaging.
#[cfg(feature = "http-client")]
#[derive(Clone)]
pub struct TelegramChannel {
    bot_token: String,
    default_chat_id: Option<String>,
    api_base: String,
    parse_mode: Option<String>,
    client: reqwest::Client,
}

#[cfg(feature = "http-client")]
impl TelegramChannel {
    pub fn new(bot_token: impl Into<String>) -> Result<Self> {
        let token = bot_token.into();
        if token.trim().is_empty()
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-'))
        {
            return Err(SyathirError::Config(
                "TelegramChannel bot_token must be non-empty ASCII [A-Za-z0-9:_-]".into(),
            ));
        }
        let client = HttpWebhookChannel::build_client(std::time::Duration::from_secs(10), false)
            .map_err(SyathirError::Config)?;
        Ok(Self {
            bot_token: token,
            default_chat_id: None,
            api_base: syathir_core::env_or("TELEGRAM_API_BASE", "https://api.telegram.org")
                .trim_end_matches('/')
                .to_string(),
            parse_mode: Some("HTML".to_string()),
            client,
        })
    }

    pub fn with_default_chat_id(mut self, chat_id: impl Into<String>) -> Self {
        self.default_chat_id = Some(chat_id.into());
        self
    }

    pub fn with_parse_mode(mut self, mode: Option<&str>) -> Self {
        self.parse_mode = mode.map(str::to_string);
        self
    }

    pub fn with_api_base(mut self, base: impl Into<String>) -> Self {
        self.api_base = base.into().trim_end_matches('/').to_string();
        self
    }

    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        if let Ok(client) = HttpWebhookChannel::build_client(timeout, false) {
            self.client = client;
        }
        self
    }

    /// Replaces the underlying `reqwest::Client`.
    ///
    /// # Security
    /// Supplying a custom client bypasses the default SSRF-hardened DNS resolver and
    /// `redirect::Policy::none()`. Ensure your custom client disables redirects and blocks private IPs.
    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        tracing::warn!(
            "TelegramChannel::with_client replaces the default SSRF-hardened HTTP client; ensure your custom client disables redirects and blocks private/metadata IPs"
        );
        self.client = client;
        self
    }

    pub fn build_payload(&self, chat_id: &str, text: &str) -> Value {
        let mut body = serde_json::json!({
            "chat_id": chat_id,
            "text": text,
        });
        if let Some(ref mode) = self.parse_mode {
            body["parse_mode"] = serde_json::json!(mode);
        }
        body
    }

    pub async fn send_message(&self, chat_id: &str, text: &str) -> Result<()> {
        let url = format!("{}/bot{}/sendMessage", self.api_base, self.bot_token);
        syathir_core::proxy::parse_and_validate_outbound_host(&url)?;
        let mut resp = self
            .client
            .post(&url)
            .json(&self.build_payload(chat_id, text))
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("Telegram request failed: {}", e.without_url()))
            })?;
        if !resp.status().is_success() {
            let status = resp.status();
            let err_body = read_bounded_error_body(&mut resp).await;
            return Err(SyathirError::Internal(format!(
                "Telegram API returned HTTP {status}: {err_body}"
            )));
        }
        Ok(())
    }
}

#[cfg(feature = "http-client")]
#[async_trait]
impl CustomChannel for TelegramChannel {
    async fn send(&self, notifiable: &dyn Notifiable, payload: Value) -> Result<()> {
        let chat_id = payload
            .get("chat_id")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or_else(|| self.default_chat_id.clone())
            .unwrap_or_else(|| notifiable.key());
        let text = payload
            .get("text")
            .and_then(|v| v.as_str())
            .or_else(|| payload.get("message").and_then(|v| v.as_str()))
            .unwrap_or("");
        self.send_message(&chat_id, text).await
    }
}

/// `WhatsAppChannel` type for messaging.
#[cfg(feature = "http-client")]
#[derive(Clone)]
pub struct WhatsAppChannel {
    phone_number_id: String,
    access_token: String,
    api_base: String,
    default_language: String,
    client: reqwest::Client,
}

#[cfg(feature = "http-client")]
impl WhatsAppChannel {
    pub fn new(
        phone_number_id: impl Into<String>,
        access_token: impl Into<String>,
    ) -> Result<Self> {
        let pid = phone_number_id.into();
        let tok = access_token.into();
        if pid.trim().is_empty()
            || tok.trim().is_empty()
            || !pid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(SyathirError::Config(
                "WhatsAppChannel requires valid ASCII [A-Za-z0-9_-] phone_number_id and non-empty access_token".into(),
            ));
        }
        let client = HttpWebhookChannel::build_client(std::time::Duration::from_secs(15), false)
            .map_err(SyathirError::Config)?;
        Ok(Self {
            phone_number_id: pid,
            access_token: tok,
            api_base: syathir_core::env_or("WHATSAPP_API_BASE", "https://graph.facebook.com/v21.0")
                .trim_end_matches('/')
                .to_string(),
            default_language: syathir_core::env_or("APP_LOCALE", "en"),
            client,
        })
    }

    pub fn with_api_base(mut self, base: impl Into<String>) -> Self {
        self.api_base = base.into().trim_end_matches('/').to_string();
        self
    }

    pub fn with_default_language(mut self, lang: impl Into<String>) -> Self {
        self.default_language = lang.into();
        self
    }

    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        if let Ok(client) = HttpWebhookChannel::build_client(timeout, false) {
            self.client = client;
        }
        self
    }

    /// Replaces the underlying `reqwest::Client`.
    ///
    /// # Security
    /// Supplying a custom client bypasses the default SSRF-hardened DNS resolver and
    /// `redirect::Policy::none()`. Ensure your custom client disables redirects and blocks private IPs.
    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        tracing::warn!(
            "WhatsAppChannel::with_client replaces the default SSRF-hardened HTTP client; ensure your custom client disables redirects and blocks private/metadata IPs"
        );
        self.client = client;
        self
    }

    pub fn build_text_payload(to_phone: &str, body: &str) -> Value {
        serde_json::json!({
            "messaging_product": "whatsapp",
            "recipient_type": "individual",
            "to": to_phone,
            "type": "text",
            "text": {
                "preview_url": false,
                "body": body,
            }
        })
    }

    pub fn build_template_payload(
        to_phone: &str,
        template_name: &str,
        language_code: &str,
        body_params: &[&str],
    ) -> Value {
        let mut tpl = serde_json::json!({
            "name": template_name,
            "language": { "code": language_code },
        });
        if !body_params.is_empty() {
            let params: Vec<Value> = body_params
                .iter()
                .map(|p| serde_json::json!({ "type": "text", "text": p }))
                .collect();
            tpl["components"] = serde_json::json!([{
                "type": "body",
                "parameters": params,
            }]);
        }
        serde_json::json!({
            "messaging_product": "whatsapp",
            "to": to_phone,
            "type": "template",
            "template": tpl,
        })
    }

    async fn post_payload(&self, payload: Value) -> Result<()> {
        let url = format!("{}/{}/messages", self.api_base, self.phone_number_id);
        syathir_core::proxy::parse_and_validate_outbound_host(&url)?;
        let mut resp = self
            .client
            .post(&url)
            .bearer_auth(&self.access_token)
            .json(&payload)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("WhatsApp API request failed: {}", e.without_url()))
            })?;
        if !resp.status().is_success() {
            let status = resp.status();
            let err_body = read_bounded_error_body(&mut resp).await;
            return Err(SyathirError::Internal(format!(
                "WhatsApp API returned HTTP {status}: {err_body}"
            )));
        }
        Ok(())
    }

    pub async fn send_text(&self, to_phone: &str, body: &str) -> Result<()> {
        self.post_payload(Self::build_text_payload(to_phone, body))
            .await
    }

    pub async fn send_template(
        &self,
        to_phone: &str,
        template_name: &str,
        language_code: &str,
        body_params: &[&str],
    ) -> Result<()> {
        self.post_payload(Self::build_template_payload(
            to_phone,
            template_name,
            language_code,
            body_params,
        ))
        .await
    }
}

#[cfg(feature = "http-client")]
#[async_trait]
impl CustomChannel for WhatsAppChannel {
    async fn send(&self, notifiable: &dyn Notifiable, payload: Value) -> Result<()> {
        let to = payload
            .get("to")
            .and_then(|v| v.as_str())
            .map_or_else(|| notifiable.key(), str::to_string);
        if let Some(tpl) = payload.get("template").and_then(|v| v.as_str()) {
            let lang = payload
                .get("language")
                .and_then(|v| v.as_str())
                .unwrap_or(&self.default_language);
            let params_owned: Vec<String> = payload
                .get("params")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let refs: Vec<&str> = params_owned.iter().map(String::as_str).collect();
            self.send_template(&to, tpl, lang, &refs).await
        } else {
            let text = payload
                .get("text")
                .and_then(|v| v.as_str())
                .or_else(|| payload.get("body").and_then(|v| v.as_str()))
                .unwrap_or("");
            self.send_text(&to, text).await
        }
    }
}

/// `SlackChannel` type for messaging.
#[cfg(feature = "http-client")]
#[derive(Clone)]
pub struct SlackChannel {
    webhook_url: String,
    default_channel: Option<String>,
    username: Option<String>,
    icon_emoji: Option<String>,
    client: reqwest::Client,
}

#[cfg(feature = "http-client")]
impl SlackChannel {
    pub fn new(webhook_url: impl Into<String>) -> Result<Self> {
        let url = webhook_url.into().trim().to_string();
        if url.is_empty() || (!url.starts_with("https://") && !url.starts_with("http://")) {
            return Err(SyathirError::Config(
                "SlackChannel requires a valid http(s):// webhook_url".into(),
            ));
        }
        let client = HttpWebhookChannel::build_client(std::time::Duration::from_secs(15), false)
            .map_err(SyathirError::Config)?;
        Ok(Self {
            webhook_url: url,
            default_channel: None,
            username: None,
            icon_emoji: None,
            client,
        })
    }

    pub fn from_env() -> Result<Self> {
        let url = std::env::var("SLACK_WEBHOOK_URL").map_err(|_| {
            SyathirError::Config("SLACK_WEBHOOK_URL environment variable is not set".into())
        })?;
        Self::new(url)
    }

    pub fn with_channel(mut self, channel: impl Into<String>) -> Self {
        let ch = channel.into();
        if !ch.trim().is_empty() {
            self.default_channel = Some(ch);
        }
        self
    }

    pub fn with_username(mut self, username: impl Into<String>) -> Self {
        let u = username.into();
        if !u.trim().is_empty() {
            self.username = Some(u);
        }
        self
    }

    pub fn with_icon_emoji(mut self, emoji: impl Into<String>) -> Self {
        let e = emoji.into();
        if !e.trim().is_empty() {
            self.icon_emoji = Some(e);
        }
        self
    }

    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        if let Ok(client) = HttpWebhookChannel::build_client(timeout, false) {
            self.client = client;
        }
        self
    }

    /// Replaces the underlying `reqwest::Client`.
    ///
    /// # Security
    /// Supplying a custom client bypasses the default SSRF-hardened DNS resolver and
    /// `redirect::Policy::none()`. Ensure your custom client disables redirects and blocks private IPs.
    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        tracing::warn!(
            "SlackChannel::with_client replaces the default SSRF-hardened HTTP client; ensure your custom client disables redirects and blocks private/metadata IPs"
        );
        self.client = client;
        self
    }

    pub fn build_payload(
        &self,
        text: &str,
        blocks: Option<Value>,
        channel_override: Option<&str>,
    ) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("text".into(), Value::String(text.to_string()));
        if let Some(b) = blocks {
            obj.insert("blocks".into(), b);
        }
        if let Some(ch) = channel_override.or(self.default_channel.as_deref()) {
            obj.insert("channel".into(), Value::String(ch.to_string()));
        }
        if let Some(ref u) = self.username {
            obj.insert("username".into(), Value::String(u.clone()));
        }
        if let Some(ref e) = self.icon_emoji {
            obj.insert("icon_emoji".into(), Value::String(e.clone()));
        }
        Value::Object(obj)
    }

    pub async fn send_message(&self, text: &str, blocks: Option<Value>) -> Result<()> {
        let payload = self.build_payload(text, blocks, None);
        self.post_payload(payload).await
    }

    async fn post_payload(&self, payload: Value) -> Result<()> {
        syathir_core::proxy::parse_and_validate_outbound_host(&self.webhook_url)?;
        let resp = self
            .client
            .post(&self.webhook_url)
            .json(&payload)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("Slack webhook request failed: {}", e.without_url()))
            })?;
        let mut resp = resp;
        if !resp.status().is_success() {
            let status = resp.status();
            let err_body = read_bounded_error_body(&mut resp).await;
            return Err(SyathirError::Internal(format!(
                "Slack webhook returned HTTP {status}: {err_body}"
            )));
        }
        Ok(())
    }
}

#[cfg(feature = "http-client")]
async fn read_bounded_error_body(resp: &mut reqwest::Response) -> String {
    const MAX_ERR_BYTES: usize = 16 * 1024;
    let mut buf = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        let remaining = MAX_ERR_BYTES.saturating_sub(buf.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        buf.extend_from_slice(&chunk[..take]);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

#[cfg(feature = "http-client")]
#[async_trait]
impl CustomChannel for SlackChannel {
    async fn send(&self, _notifiable: &dyn Notifiable, payload: Value) -> Result<()> {
        let text = payload
            .get("text")
            .and_then(|v| v.as_str())
            .or_else(|| payload.get("message").and_then(|v| v.as_str()))
            .unwrap_or("");
        let blocks = payload.get("blocks").cloned();
        let ch = payload.get("channel").and_then(|v| v.as_str());
        self.post_payload(self.build_payload(text, blocks, ch))
            .await
    }
}

#[cfg(all(test, feature = "http-client"))]
mod messaging_channel_tests {
    use super::*;

    #[test]
    fn telegram_whatsapp_and_slack_payload_builders_work() {
        assert!(TelegramChannel::new("").is_err());
        let tg = TelegramChannel::new("123456:ABC").unwrap();
        let tp = tg.build_payload("-100999", "<b>Invoice #1</b> paid");
        assert_eq!(tp["chat_id"], "-100999");
        assert_eq!(tp["parse_mode"], "HTML");

        assert!(WhatsAppChannel::new("", "tok").is_err());
        let wa_txt = WhatsAppChannel::build_text_payload("15550100123", "Hello World!");
        assert_eq!(wa_txt["messaging_product"], "whatsapp");
        assert_eq!(wa_txt["to"], "15550100123");
        assert_eq!(wa_txt["text"]["body"], "Hello World!");

        let wa_tpl = WhatsAppChannel::build_template_payload(
            "15550100123",
            "invoice_reminder",
            "en",
            &["INV-2026-001", "$150.00"],
        );
        assert_eq!(wa_tpl["template"]["name"], "invoice_reminder");
        assert_eq!(
            wa_tpl["template"]["components"][0]["parameters"][1]["text"],
            "$150.00"
        );

        assert!(SlackChannel::new("not-a-url").is_err());
        let slack = SlackChannel::new("https://hooks.slack.com/services/T00/B00/XXX")
            .unwrap()
            .with_channel("#alerts")
            .with_username("SyathirBot")
            .with_icon_emoji(":rocket:");
        let sp = slack.build_payload(
            "Deployment succeeded",
            Some(serde_json::json!([{ "type": "section", "text": { "type": "mrkdwn", "text": "*OK*" } }])),
            None,
        );
        assert_eq!(sp["text"], "Deployment succeeded");
        assert_eq!(sp["channel"], "#alerts");
        assert_eq!(sp["username"], "SyathirBot");
        assert_eq!(sp["icon_emoji"], ":rocket:");
        assert_eq!(sp["blocks"][0]["type"], "section");

        let sigs = sign_outgoing_standard_webhook(
            &[
                "whsec_c2VjcmV0MQ==".to_string(),
                "whsec_c2VjcmV0Mg==".to_string(),
            ],
            "msg_123",
            1_700_000_000,
            br#"{"ok":true}"#,
        )
        .unwrap();
        let parts: Vec<&str> = sigs.split_whitespace().collect();
        assert_eq!(parts.len(), 2);
        assert!(parts[0].starts_with("v1,"));
        assert!(parts[1].starts_with("v1,"));
        assert_ne!(parts[0], parts[1]);
    }
}
