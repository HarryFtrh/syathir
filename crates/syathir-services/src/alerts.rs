use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use syathir_core::{current_timestamp_ms, Result};

/// Enumeration of `AlertSeverity` variants for alerts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertSeverity {
    Warning,
    Critical,
}

/// Enumeration of `AlertSource` variants for alerts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertSource {
    Scheduler,
    Worker,
}

/// Variants representing `AlertKind` in alerts.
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

/// Event or record entry `AlertEvent` for alerts.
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

/// Request or input payload `AlertEventParams` for alerts.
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

/// Trait defining `ScheduleAlertSink` behavior for alerts.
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
    events: Arc<RwLock<std::collections::VecDeque<AlertEvent>>>,
    max_events: usize,
}

impl Default for InMemoryAlertSink {
    fn default() -> Self {
        Self {
            events: Arc::new(RwLock::new(std::collections::VecDeque::new())),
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
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    pub fn clear(&self) {
        self.events
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

#[async_trait]
impl ScheduleAlertSink for InMemoryAlertSink {
    async fn notify(&self, event: &AlertEvent) -> Result<()> {
        let mut guard = self
            .events
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.len() >= self.max_events {
            guard.pop_front();
        }
        guard.push_back(event.clone());
        Ok(())
    }
}

pub type AlertCallbackFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;
pub type AlertCallbackFn = Arc<dyn Fn(AlertEvent) -> AlertCallbackFuture + Send + Sync>;

/// `CallbackAlertSink` type for alerts.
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

/// `WebhookAlertSink` type for alerts.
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
            .dns_resolver(Arc::new(crate::SafeOutboundDnsResolver))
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
            .dns_resolver(Arc::new(crate::SafeOutboundDnsResolver))
            .build()
            .map_err(|e| format!("Failed to build SSRF-hardened WebhookAlertSink client: {e}"));
        self
    }

    /// Replaces the underlying `reqwest::Client`.
    ///
    /// # Security
    /// Supplying a custom client bypasses the default SSRF-hardened DNS resolver and
    /// `redirect::Policy::none()`. Ensure your custom client disables redirects and blocks private IPs.
    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        tracing::warn!(
            "WebhookAlertSink::with_client replaces the default SSRF-hardened HTTP client; ensure your custom client disables redirects and blocks private/metadata IPs"
        );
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

/// Dispatches an alert to all sinks concurrently without propagating network/IO errors back into callers.
pub(crate) async fn dispatch_alerts(sinks: &[Arc<dyn ScheduleAlertSink>], event: &AlertEvent) {
    if sinks.is_empty() {
        return;
    }
    let mut set = tokio::task::JoinSet::new();
    for sink in sinks {
        let sink = sink.clone();
        let event = event.clone();
        set.spawn(async move {
            if let Err(err) = sink.notify(&event).await {
                tracing::error!(
                    alert_id = %event.id,
                    target = %event.task_or_job,
                    error = %err,
                    "Failed to deliver reliability alert"
                );
            }
        });
    }
    while set.join_next().await.is_some() {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use syathir_core::SyathirError;

    fn sample_event(severity: AlertSeverity, target: &str, msg: &str) -> AlertEvent {
        AlertEvent::from_params(AlertEventParams {
            source: AlertSource::Scheduler,
            kind: AlertKind::TaskFailed,
            severity,
            task_or_job: target.to_string(),
            attempt: 1,
            max_attempts: 3,
            message: msg.to_string(),
            traceparent: Some("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".into()),
        })
    }

    #[tokio::test]
    async fn in_memory_alert_sink_bounded_capacity_and_clear() {
        let sink = InMemoryAlertSink::new().with_capacity(2);
        let e1 = sample_event(AlertSeverity::Warning, "job-1", "first");
        let e2 = sample_event(AlertSeverity::Warning, "job-2", "second");
        let e3 = sample_event(AlertSeverity::Critical, "job-3", "third");

        sink.notify(&e1).await.unwrap();
        sink.notify(&e2).await.unwrap();
        assert_eq!(sink.events().len(), 2);

        // Exceeding capacity evicts the oldest event (FIFO).
        sink.notify(&e3).await.unwrap();
        let captured = sink.events();
        assert_eq!(captured.len(), 2);
        assert_eq!(captured[0].task_or_job, "job-2");
        assert_eq!(captured[1].task_or_job, "job-3");

        // Draining via clear() empties the buffer.
        sink.clear();
        assert!(sink.events().is_empty());

        // with_capacity(0) clamps to at least 1.
        let min_sink = InMemoryAlertSink::new().with_capacity(0);
        min_sink.notify(&e1).await.unwrap();
        min_sink.notify(&e2).await.unwrap();
        assert_eq!(min_sink.events().len(), 1);
        assert_eq!(min_sink.events()[0].task_or_job, "job-2");
    }

    #[tokio::test]
    async fn callback_alert_sink_delivers_event_and_propagates_errors() {
        let seen = Arc::new(AtomicUsize::new(0));
        let seen_clone = seen.clone();
        let ok_sink = CallbackAlertSink::new(move |ev| {
            let counter = seen_clone.clone();
            async move {
                assert_eq!(ev.task_or_job, "sync-billing");
                counter.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        });

        let event = sample_event(AlertSeverity::Warning, "sync-billing", "timeout");
        ok_sink.notify(&event).await.unwrap();
        assert_eq!(seen.load(Ordering::SeqCst), 1);

        let err_sink = CallbackAlertSink::new(|_ev| async {
            Err(SyathirError::Internal("downstream unavailable".into()))
        });
        let err = err_sink.notify(&event).await.unwrap_err();
        assert!(err.to_string().contains("downstream unavailable"));
    }

    #[tokio::test]
    async fn tracing_alert_sink_succeeds_for_warning_and_critical() {
        let sink = TracingAlertSink;
        let warn_ev = sample_event(AlertSeverity::Warning, "cleanup", "slow run");
        let crit_ev = sample_event(AlertSeverity::Critical, "payouts", "dead lettered");

        sink.notify(&warn_ev).await.unwrap();
        sink.notify(&crit_ev).await.unwrap();
    }

    #[tokio::test]
    async fn dispatch_alerts_does_not_abort_remaining_sinks_on_error() {
        let failing = Arc::new(CallbackAlertSink::new(|_ev| async {
            Err(SyathirError::Internal("boom".into()))
        }));
        let memory = Arc::new(InMemoryAlertSink::new());
        let sinks: Vec<Arc<dyn ScheduleAlertSink>> = vec![failing, memory.clone()];

        let ev = sample_event(AlertSeverity::Critical, "reconcile", "failed");
        dispatch_alerts(&sinks, &ev).await;

        assert_eq!(memory.events().len(), 1);
        assert_eq!(memory.events()[0].id, ev.id);
    }

    #[cfg(feature = "notify")]
    #[tokio::test]
    async fn notifier_alert_sink_delivers_to_mail_database_and_webhook_channels() {
        use crate::mail::{Mail, MemoryMailer};
        use crate::notify::{Channel, MemoryDatabase, MemoryWebhookChannel, Notifiable, Notifier};

        struct OnCallRecipient;
        impl Notifiable for OnCallRecipient {
            fn route_notification_for_mail(&self) -> Option<String> {
                Some("oncall@example.com".into())
            }
            fn route_notification_for_webhook(&self) -> Option<String> {
                Some("https://hooks.example.com/alerts".into())
            }
            fn key(&self) -> String {
                "oncall-team".into()
            }
        }

        let mail_store = MemoryMailer::new();
        let db_store = MemoryDatabase::new();
        let webhook_store = MemoryWebhookChannel::new();

        let notifier = Notifier::new()
            .with_mail(Mail::memory(mail_store.clone()))
            .with_database(db_store.clone())
            .with_webhook(webhook_store.clone());

        let recipient: Arc<dyn Notifiable> = Arc::new(OnCallRecipient);

        // Default channels: Mail + Database.
        let sink = NotifierAlertSink::new(notifier.clone(), recipient.clone());
        let ev = sample_event(AlertSeverity::Critical, "nightly-backup", "disk full");
        sink.notify(&ev).await.unwrap();

        assert!(mail_store.assert_sent_to("oncall@example.com").await);
        let db_rows = db_store.for_user("oncall-team").await;
        assert_eq!(db_rows.len(), 1);
        assert_eq!(db_rows[0].data["task_or_job"], "nightly-backup");
        assert_eq!(db_rows[0].data["message"], "disk full");

        // Custom channel override: Webhook only.
        let webhook_sink =
            NotifierAlertSink::new(notifier, recipient).with_channels(vec![Channel::Webhook]);
        webhook_sink.notify(&ev).await.unwrap();

        let hooks = webhook_store.all().await;
        assert_eq!(hooks.len(), 1);
        assert_eq!(hooks[0].0, "https://hooks.example.com/alerts");
        assert_eq!(hooks[0].1["task_or_job"], "nightly-backup");
    }

    #[cfg(feature = "http-client")]
    #[tokio::test]
    async fn webhook_alert_sink_rejects_private_ips_and_ssrf_targets() {
        let ev = sample_event(AlertSeverity::Critical, "worker-pool", "exited");
        let ssrf_urls = [
            "http://127.0.0.1:8080/webhook",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/internal",
            "http://192.168.1.10/hook",
            "http://[::1]:9000/hook",
            "http://localhost/hook",
        ];

        for url in ssrf_urls {
            let sink = WebhookAlertSink::new(url).with_bearer_token("secret-token");
            let result = sink.notify(&ev).await;
            assert!(
                result.is_err(),
                "WebhookAlertSink must reject private/SSRF URL: {url}"
            );
        }
    }
}
