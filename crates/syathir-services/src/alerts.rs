use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use syathir_core::{current_timestamp_ms, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertSeverity {
    Warning,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertSource {
    Scheduler,
    Worker,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum AlertKind {
    TaskFailed,
    TaskDeadLettered,
    ConsecutiveFailures { count: u32 },
    LockAcquireFailed,
    LockExtendFailed,
    LockReleaseFailed,
    OverlapSkipped,
    WorkerJobDeadLettered,
    WorkerPoolExited,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlertEvent {
    pub id: String,
    pub source: AlertSource,
    pub kind: AlertKind,
    pub severity: AlertSeverity,
    pub task_or_job: String,
    pub attempt: u32,
    pub max_attempts: u32,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traceparent: Option<String>,
    pub occurred_at_ms: i64,
}

#[derive(Debug, Clone)]
pub struct AlertEventParams {
    pub source: AlertSource,
    pub kind: AlertKind,
    pub severity: AlertSeverity,
    pub task_or_job: String,
    pub attempt: u32,
    pub max_attempts: u32,
    pub message: String,
    pub traceparent: Option<String>,
}

impl AlertEvent {
    pub fn from_params(params: AlertEventParams) -> Self {
        Self {
            id: format!("alert-{}", uuid::Uuid::new_v4()),
            source: params.source,
            kind: params.kind,
            severity: params.severity,
            task_or_job: params.task_or_job,
            attempt: params.attempt,
            max_attempts: params.max_attempts,
            message: params.message,
            traceparent: params.traceparent,
            occurred_at_ms: current_timestamp_ms(),
        }
    }
}

#[async_trait]
pub trait ScheduleAlertSink: Send + Sync {
    async fn notify(&self, event: &AlertEvent) -> Result<()>;
}

/// Emits structured `tracing` events without failing callers.
#[derive(Debug, Default, Clone)]
pub struct TracingAlertSink;

#[async_trait]
impl ScheduleAlertSink for TracingAlertSink {
    async fn notify(&self, event: &AlertEvent) -> Result<()> {
        match event.severity {
            AlertSeverity::Warning => tracing::warn!(
                alert_id = %event.id,
                source = ?event.source,
                kind = ?event.kind,
                target = %event.task_or_job,
                attempt = event.attempt,
                max_attempts = event.max_attempts,
                traceparent = ?event.traceparent,
                "{}",
                event.message
            ),
            AlertSeverity::Critical => tracing::error!(
                alert_id = %event.id,
                source = ?event.source,
                kind = ?event.kind,
                target = %event.task_or_job,
                attempt = event.attempt,
                max_attempts = event.max_attempts,
                traceparent = ?event.traceparent,
                "{}",
                event.message
            ),
        }
        Ok(())
    }
}

/// Captures alerts in memory for inspection and automated tests.
#[derive(Debug, Clone)]
pub struct InMemoryAlertSink {
    events: Arc<RwLock<Vec<AlertEvent>>>,
    max_events: usize,
}

impl Default for InMemoryAlertSink {
    fn default() -> Self {
        Self {
            events: Arc::new(RwLock::new(Vec::new())),
            max_events: syathir_core::env_parse("ALERT_MEMORY_MAX_EVENTS", 1000usize)
                .unwrap_or(1000)
                .max(1),
        }
    }
}

impl InMemoryAlertSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(mut self, max_events: usize) -> Self {
        self.max_events = max_events.max(1);
        self
    }

    pub fn events(&self) -> Vec<AlertEvent> {
        self.events
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn clear(&self) {
        self.events
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

#[async_trait]
impl ScheduleAlertSink for InMemoryAlertSink {
    async fn notify(&self, event: &AlertEvent) -> Result<()> {
        let mut guard = self.events.write().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= self.max_events {
            guard.remove(0);
        }
        guard.push(event.clone());
        Ok(())
    }
}

pub type AlertCallbackFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;
pub type AlertCallbackFn = Arc<dyn Fn(AlertEvent) -> AlertCallbackFuture + Send + Sync>;

#[derive(Clone)]
pub struct CallbackAlertSink {
    handler: AlertCallbackFn,
}

impl CallbackAlertSink {
    pub fn new<F, Fut>(handler: F) -> Self
    where
        F: Fn(AlertEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self {
            handler: Arc::new(move |ev| Box::pin(handler(ev))),
        }
    }
}

#[async_trait]
impl ScheduleAlertSink for CallbackAlertSink {
    async fn notify(&self, event: &AlertEvent) -> Result<()> {
        (self.handler)(event.clone()).await
    }
}

#[cfg(feature = "http-client")]
struct SafeAlertDnsResolver;

#[cfg(feature = "http-client")]
impl reqwest::dns::Resolve for SafeAlertDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?
                .collect();
            let allow_private = syathir_core::env_bool("OUTBOUND_ALLOW_PRIVATE_NET", false)
                || syathir_core::env_bool("SYATHIR_ALLOW_PRIVATE_WEBHOOKS", false);
            let mut safe = Vec::with_capacity(addrs.len());
            for addr in addrs {
                if !allow_private && syathir_core::proxy::is_private_or_reserved_ip(&addr.ip()) {
                    return Err(Box::new(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!(
                            "Blocked webhook alert to private/reserved IP {} for host {host}",
                            addr.ip()
                        ),
                    ))
                        as Box<dyn std::error::Error + Send + Sync>);
                }
                safe.push(addr);
            }
            let iter: reqwest::dns::Addrs = Box::new(safe.into_iter());
            Ok(iter)
        })
    }
}

#[cfg(feature = "http-client")]
#[derive(Clone)]
pub struct WebhookAlertSink {
    client: std::result::Result<reqwest::Client, String>,
    url: String,
    bearer_token: Option<String>,
}

#[cfg(feature = "http-client")]
impl WebhookAlertSink {
    pub fn new(url: impl Into<String>) -> Self {
        let timeout_secs = syathir_core::env_parse("ALERT_WEBHOOK_TIMEOUT_SECS", 5u64)
            .unwrap_or(5)
            .max(1);
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(timeout_secs))
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(SafeAlertDnsResolver))
            .build()
            .map_err(|e| format!("Failed to build SSRF-hardened WebhookAlertSink client: {e}"));
        Self {
            client,
            url: url.into(),
            bearer_token: None,
        }
    }

    pub fn with_bearer_token(mut self, token: impl Into<String>) -> Self {
        self.bearer_token = Some(token.into());
        self
    }

    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.client = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(SafeAlertDnsResolver))
            .build()
            .map_err(|e| format!("Failed to build SSRF-hardened WebhookAlertSink client: {e}"));
        self
    }

    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        self.client = Ok(client);
        self
    }
}

#[cfg(feature = "http-client")]
#[async_trait]
impl ScheduleAlertSink for WebhookAlertSink {
    async fn notify(&self, event: &AlertEvent) -> Result<()> {
        syathir_core::proxy::parse_and_validate_outbound_host(&self.url)?;
        let client = self
            .client
            .as_ref()
            .map_err(|e| syathir_core::SyathirError::Config(e.clone()))?;
        let mut req = client.post(&self.url).json(event);
        if let Some(ref token) = self.bearer_token {
            req = req.bearer_auth(token);
        }
        let resp = req.send().await.map_err(|e| {
            syathir_core::SyathirError::Internal(format!(
                "Webhook alert error: {}",
                e.without_url()
            ))
        })?;
        if !resp.status().is_success() {
            return Err(syathir_core::SyathirError::Internal(format!(
                "Webhook alert returned HTTP {}",
                resp.status()
            )));
        }
        Ok(())
    }
}

#[cfg(feature = "notify")]
mod notify_bridge {
    use super::*;
    use crate::mail::Message;
    use crate::notify::{Channel, Notifiable, Notification, Notifier};
    use serde_json::{json, Value};

    struct AlertNotification<'a>(&'a AlertEvent, &'a [Channel]);

    #[async_trait]
    impl Notification for AlertNotification<'_> {
        fn via(&self) -> Vec<Channel> {
            self.1.to_vec()
        }

        async fn to_mail(&self, notifiable: &dyn Notifiable) -> Result<Option<Message>> {
            let Some(to) = notifiable.route_notification_for_mail() else {
                return Ok(None);
            };
            let app_label = syathir_core::env_or("APP_NAME", syathir_core::DEFAULT_APP_NAME);
            let subject = format!(
                "[{app_label} {:?} Alert] {} ({:?})",
                self.0.severity, self.0.task_or_job, self.0.kind
            );
            let body = format!(
                "Source: {:?}\nTarget: {}\nAttempt: {}/{}\nTrace: {}\nMessage: {}",
                self.0.source,
                self.0.task_or_job,
                self.0.attempt,
                self.0.max_attempts,
                self.0.traceparent.as_deref().unwrap_or("-"),
                self.0.message
            );
            Ok(Some(Message::to(to).subject(subject).body(body)))
        }

        async fn to_database(&self, _notifiable: &dyn Notifiable) -> Result<Option<Value>> {
            Ok(Some(json!(self.0)))
        }

        async fn to_webhook(&self, _notifiable: &dyn Notifiable) -> Result<Option<Value>> {
            Ok(Some(json!(self.0)))
        }
    }

    /// Bridges [`AlertEvent`] notifications into [`Notifier`] (`Mail`, `Database`, `Webhook`, custom channels).
    #[derive(Clone)]
    pub struct NotifierAlertSink {
        notifier: Notifier,
        recipient: Arc<dyn Notifiable>,
        channels: Vec<Channel>,
    }

    impl NotifierAlertSink {
        pub fn new(notifier: Notifier, recipient: Arc<dyn Notifiable>) -> Self {
            Self {
                notifier,
                recipient,
                channels: vec![Channel::Mail, Channel::Database],
            }
        }

        pub fn with_channels(mut self, channels: Vec<Channel>) -> Self {
            self.channels = channels;
            self
        }
    }

    #[async_trait]
    impl ScheduleAlertSink for NotifierAlertSink {
        async fn notify(&self, event: &AlertEvent) -> Result<()> {
            self.notifier
                .send(&*self.recipient, AlertNotification(event, &self.channels))
                .await
        }
    }
}

#[cfg(feature = "notify")]
pub use notify_bridge::NotifierAlertSink;

/// Dispatches an alert to all sinks without propagating network/IO errors back into callers.
pub(crate) async fn dispatch_alerts(sinks: &[Arc<dyn ScheduleAlertSink>], event: &AlertEvent) {
    for sink in sinks {
        if let Err(err) = sink.notify(event).await {
            tracing::error!(
                alert_id = %event.id,
                target = %event.task_or_job,
                error = %err,
                "Failed to deliver reliability alert"
            );
        }
    }
}
