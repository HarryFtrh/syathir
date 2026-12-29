use std::future::Future;
use std::pin::Pin;
#[cfg(test)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::Local;
use syathir_core::{
    current_timestamp_ms, with_trace_context, Result, SyathirError, W3cBaggage, W3cTraceContext,
};
use tokio::sync::{Mutex, RwLock};
use tokio::task::JoinSet;
use tokio::time::sleep;
use tracing::Instrument;

use crate::alerts::{dispatch_alerts, AlertEventParams};
use crate::retry::{format_panic_payload, CatchUnwindFuture};

#[cfg(feature = "notify")]
pub use crate::alerts::NotifierAlertSink;
#[cfg(feature = "http-client")]
pub use crate::alerts::WebhookAlertSink;
pub use crate::alerts::{
    AlertEvent, AlertKind, AlertSeverity, AlertSource, CallbackAlertSink, InMemoryAlertSink,
    ScheduleAlertSink, TracingAlertSink,
};
pub use crate::retry::{BackoffStrategy, RetryCondition, RetryPolicy};

pub type BoxFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;
pub type JobFn = Arc<dyn Fn() -> BoxFuture + Send + Sync>;

pub type HookFuture = Pin<Box<dyn Future<Output = ()> + Send>>;
pub type HookFn = Arc<dyn Fn() -> HookFuture + Send + Sync>;
pub type ErrorHookFn = Arc<dyn Fn(String) -> HookFuture + Send + Sync>;

mod cron_expr;
mod locks;
pub mod store;

use cron_expr::CronSchedule;

#[cfg(feature = "redis-schedule")]
pub use locks::RedisScheduleLockDriver;
#[cfg(feature = "database-schedule")]
pub use locks::{DatabaseScheduleLockDriver, DEFAULT_SCHEDULE_LOCKS_TABLE};
pub use locks::{InMemoryScheduleLockDriver, ScheduleLockDriver};

#[cfg(feature = "database-schedule")]
pub use store::{
    DatabaseScheduleStore, DEFAULT_SCHEDULE_DEAD_LETTERS_TABLE, DEFAULT_SCHEDULE_RUNS_TABLE,
};
pub use store::{
    InMemoryScheduleStore, ScheduleDeadLetter, ScheduleRunRecord, ScheduleRunStatus, ScheduleStore,
};

#[derive(Clone)]
pub enum Trigger {
    Cron(String),
    Every(Duration),
}

impl Trigger {
    pub fn describe(&self) -> String {
        match self {
            Self::Cron(c) => format!("cron:{c}"),
            Self::Every(d) => format!("every:{}s", d.as_secs()),
        }
    }
}

#[derive(Clone)]
pub struct Task {
    pub name: String,
    pub trigger: Trigger,
    job: JobFn,
    pub without_overlapping: bool,
    pub on_one_server: bool,
    pub lock_ttl: Duration,
    pub timezone_offset_secs: Option<i32>,
    pub retry_policy: RetryPolicy,
    pub timeout: Option<Duration>,
    pub alert_after_consecutive_failures: Option<u32>,
    pub alert_on_overlap: bool,
    lock_driver: Option<Arc<dyn ScheduleLockDriver>>,
    store: Option<Arc<dyn ScheduleStore>>,
    alert_sinks: Vec<Arc<dyn ScheduleAlertSink>>,
    node_id: Option<String>,
    running: Arc<Mutex<()>>,
    consecutive_failures: Arc<AtomicU32>,
    last_run_instant: Arc<RwLock<Option<Instant>>>,
    last_run_minute: Arc<RwLock<Option<i64>>>,
    last_run_second: Arc<RwLock<Option<i64>>>,
    on_success: Option<HookFn>,
    on_failure: Option<ErrorHookFn>,
}

static DEFAULT_PROCESS_LOCK_DRIVER: std::sync::OnceLock<Arc<dyn ScheduleLockDriver>> =
    std::sync::OnceLock::new();

fn default_process_lock_driver() -> Arc<dyn ScheduleLockDriver> {
    DEFAULT_PROCESS_LOCK_DRIVER
        .get_or_init(|| Arc::new(InMemoryScheduleLockDriver::new()))
        .clone()
}

fn default_node_id() -> String {
    format!("node-{}", &uuid::Uuid::new_v4().simple().to_string()[..12])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FireMode {
    Scheduled,
    Replay,
}

impl Task {
    fn base(name: impl Into<String>, trigger: Trigger, job: JobFn) -> Self {
        Self {
            name: name.into(),
            trigger,
            job,
            without_overlapping: false,
            on_one_server: false,
            lock_ttl: Duration::from_secs(
                syathir_core::env_parse("SCHEDULE_LOCK_TTL_SECS", 300u64)
                    .unwrap_or(300)
                    .max(5),
            ),
            timezone_offset_secs: None,
            retry_policy: RetryPolicy::no_retry(),
            timeout: None,
            alert_after_consecutive_failures: None,
            alert_on_overlap: false,
            lock_driver: None,
            store: None,
            alert_sinks: Vec::new(),
            node_id: None,
            running: Arc::new(Mutex::new(())),
            consecutive_failures: Arc::new(AtomicU32::new(0)),
            last_run_instant: Arc::new(RwLock::new(None)),
            last_run_minute: Arc::new(RwLock::new(None)),
            last_run_second: Arc::new(RwLock::new(None)),
            on_success: None,
            on_failure: None,
        }
    }

    pub fn cron(name: impl Into<String>, expr: impl Into<String>, job: JobFn) -> Self {
        Self::base(name, Trigger::Cron(expr.into()), job)
    }

    pub fn every(name: impl Into<String>, every: Duration, job: JobFn) -> Self {
        Self::base(name, Trigger::Every(every), job)
    }

    pub fn every_minute(name: impl Into<String>, job: JobFn) -> Self {
        Self::cron(name, every_minute(), job)
    }

    pub fn hourly(name: impl Into<String>, job: JobFn) -> Self {
        Self::cron(name, hourly(), job)
    }

    pub fn daily(name: impl Into<String>, job: JobFn) -> Self {
        Self::cron(name, daily(), job)
    }

    pub fn daily_at(name: impl Into<String>, hour: u32, minute: u32, job: JobFn) -> Self {
        Self::cron(name, daily_at(hour, minute), job)
    }

    pub fn weekly(name: impl Into<String>, job: JobFn) -> Self {
        Self::cron(name, weekly(), job)
    }

    pub fn monthly(name: impl Into<String>, job: JobFn) -> Self {
        Self::cron(name, monthly(), job)
    }

    pub fn weekdays(name: impl Into<String>, job: JobFn) -> Self {
        Self::cron(name, weekdays(), job)
    }

    pub fn weekends(name: impl Into<String>, job: JobFn) -> Self {
        Self::cron(name, weekends(), job)
    }

    pub fn without_overlapping(mut self) -> Self {
        self.without_overlapping = true;
        self
    }

    pub fn on_one_server(mut self) -> Self {
        self.on_one_server = true;
        self
    }

    pub fn with_lock_driver(mut self, driver: Arc<dyn ScheduleLockDriver>) -> Self {
        self.lock_driver = Some(driver);
        self
    }

    pub fn with_lock_ttl(mut self, ttl: Duration) -> Self {
        self.lock_ttl = ttl;
        self
    }

    pub fn with_retry_policy(mut self, policy: RetryPolicy) -> Self {
        self.retry_policy = policy;
        self
    }

    /// Convenience builder enabling exponential backoff retries for up to `max_attempts`.
    pub fn retries(mut self, max_attempts: u32) -> Self {
        self.retry_policy = RetryPolicy::exponential(max_attempts, 200);
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    pub fn alert_after_failures(mut self, consecutive_failures: u32) -> Self {
        self.alert_after_consecutive_failures = Some(consecutive_failures.max(1));
        self
    }

    pub fn alert_on_overlap(mut self, enabled: bool) -> Self {
        self.alert_on_overlap = enabled;
        self
    }

    pub fn with_store(mut self, store: Arc<dyn ScheduleStore>) -> Self {
        self.store = Some(store);
        self
    }

    pub fn with_alert_sink(mut self, sink: Arc<dyn ScheduleAlertSink>) -> Self {
        self.alert_sinks.push(sink);
        self
    }

    pub fn with_node_id(mut self, node_id: impl Into<String>) -> Self {
        self.node_id = Some(node_id.into());
        self
    }

    fn resolved_node_id(&self) -> String {
        self.node_id.clone().unwrap_or_else(default_node_id)
    }

    pub fn on_success<F, Fut>(mut self, f: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_success = Some(Arc::new(move || Box::pin(f())));
        self
    }

    pub fn on_failure<F, Fut>(mut self, f: F) -> Self
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_failure = Some(Arc::new(move |err: String| Box::pin(f(err))));
        self
    }

    pub fn with_timezone_offset(mut self, offset_secs: i32) -> Self {
        self.timezone_offset_secs = Some(offset_secs);
        self
    }

    pub fn utc(mut self) -> Self {
        self.timezone_offset_secs = Some(0);
        self
    }

    fn current_minute(&self) -> Result<i64> {
        match parse_timezone_offset(self.timezone_offset_secs)? {
            Some(tz) => {
                Ok((chrono::Utc::now().timestamp() + tz.local_minus_utc() as i64).div_euclid(60))
            }
            None => {
                use chrono::Offset;
                let now = Local::now();
                Ok((now.timestamp() + now.offset().fix().local_minus_utc() as i64).div_euclid(60))
            }
        }
    }

    fn current_second(&self) -> Result<i64> {
        match parse_timezone_offset(self.timezone_offset_secs)? {
            Some(tz) => Ok(chrono::Utc::now().timestamp() + tz.local_minus_utc() as i64),
            None => {
                use chrono::Offset;
                let now = Local::now();
                Ok(now.timestamp() + now.offset().fix().local_minus_utc() as i64)
            }
        }
    }

    pub(super) fn is_sub_minute_cron(&self) -> bool {
        matches!(&self.trigger, Trigger::Cron(expr) if is_sub_minute_cron(expr))
    }

    pub(super) fn current_cron_slot(&self) -> Result<i64> {
        if self.is_sub_minute_cron() {
            self.current_second()
        } else {
            self.current_minute()
        }
    }

    pub async fn is_due(&self) -> Result<bool> {
        match &self.trigger {
            Trigger::Every(duration) => {
                let last = *self.last_run_instant.read().await;
                match last {
                    None => Ok(true),
                    Some(inst) => Ok(inst.elapsed() >= *duration),
                }
            }
            Trigger::Cron(expr) => {
                if is_sub_minute_cron(expr) {
                    let current_second = self.current_second()?;
                    let last = *self.last_run_second.read().await;
                    if last == Some(current_second) {
                        return Ok(false);
                    }
                    cron_matches_current_second(expr, self.timezone_offset_secs)
                } else {
                    let current_minute = self.current_minute()?;
                    let last = *self.last_run_minute.read().await;
                    if last == Some(current_minute) {
                        return Ok(false);
                    }
                    cron_matches_current_minute(expr, self.timezone_offset_secs)
                }
            }
        }
    }

    pub async fn fire(&self) -> Result<bool> {
        let current_slot = self.current_cron_slot()?;
        if let Trigger::Cron(ref expr) = self.trigger {
            if is_sub_minute_cron(expr) {
                if *self.last_run_second.read().await == Some(current_slot) {
                    return Ok(false);
                }
            } else if *self.last_run_minute.read().await == Some(current_slot) {
                return Ok(false);
            }
        }

        let run_id = format!("run-{}", uuid::Uuid::new_v4());
        let trace_ctx = W3cTraceContext::new_root();
        let mut baggage = W3cBaggage::new();
        baggage.insert("schedule.task", &self.name);
        baggage.insert("schedule.run_id", &run_id);

        if self.on_one_server {
            return self
                .fire_distributed(
                    current_slot,
                    &run_id,
                    trace_ctx,
                    baggage,
                    FireMode::Scheduled,
                )
                .await;
        }

        self.execute_job(
            current_slot,
            &run_id,
            trace_ctx,
            baggage,
            FireMode::Scheduled,
        )
        .await
    }

    async fn fire_distributed(
        &self,
        current_minute: i64,
        run_id: &str,
        trace_ctx: W3cTraceContext,
        baggage: W3cBaggage,
        mode: FireMode,
    ) -> Result<bool> {
        let driver: Arc<dyn ScheduleLockDriver> = match &self.lock_driver {
            Some(d) => d.clone(),
            None => {
                tracing::warn!(
                    task = %self.name,
                    "Task is configured with on_one_server() without an explicit distributed ScheduleLockDriver; using process-local lock driver"
                );
                default_process_lock_driver()
            }
        };

        let slot_lock = if mode == FireMode::Scheduled {
            let (slot_key, slot_ttl) = match &self.trigger {
                Trigger::Cron(expr) if is_sub_minute_cron(expr) => (
                    format!("schedule:slot:{}:sec:{current_minute}", self.name),
                    Duration::from_secs(5),
                ),
                Trigger::Cron(_) => (
                    format!("schedule:slot:{}:min:{current_minute}", self.name),
                    Duration::from_secs(65).max(self.lock_ttl),
                ),
                Trigger::Every(interval) => {
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as u64;
                    let interval_ms = (interval.as_millis() as u64).max(1);
                    let bucket = now_ms / interval_ms;
                    (
                        format!("schedule:slot:{}:iv:{bucket}", self.name),
                        *interval,
                    )
                }
            };

            let slot_token = match driver.acquire_with_token(&slot_key, slot_ttl).await {
                Ok(tok) => tok,
                Err(err) => {
                    self.emit_alert(AlertEvent::from_params(AlertEventParams {
                        source: AlertSource::Scheduler,
                        kind: AlertKind::LockAcquireFailed,
                        severity: AlertSeverity::Critical,
                        task_or_job: self.name.clone(),
                        attempt: 0,
                        max_attempts: self.retry_policy.max_attempts.max(1),
                        message: format!("Failed to acquire schedule slot lock: {err}"),
                        traceparent: Some(trace_ctx.to_traceparent()),
                    }))
                    .await;
                    return Err(err);
                }
            };

            let Some(slot_token) = slot_token else {
                if let Trigger::Cron(ref expr) = self.trigger {
                    if is_sub_minute_cron(expr) {
                        *self.last_run_second.write().await = Some(current_minute);
                    } else {
                        *self.last_run_minute.write().await = Some(current_minute);
                    }
                }
                *self.last_run_instant.write().await = Some(Instant::now());
                self.record_skip(
                    run_id,
                    ScheduleRunStatus::SkippedLock,
                    "time slot already claimed by another cluster node",
                    &trace_ctx,
                    &baggage,
                )
                .await;
                tracing::info!(
                    task = %self.name,
                    "task execution skipped: time slot already claimed by another cluster node"
                );
                return Ok(false);
            };
            Some((slot_key, slot_token))
        } else {
            None
        };

        let exec_key = format!("schedule:exec:{}", self.name);
        let exec_token = match driver.acquire_with_token(&exec_key, self.lock_ttl).await {
            Ok(tok) => tok,
            Err(err) => {
                if let Some((ref slot_key, ref slot_token)) = slot_lock {
                    self.release_lock_with_alert(
                        &*driver, slot_key, slot_token, "slot", &trace_ctx,
                    )
                    .await;
                }
                self.emit_alert(AlertEvent::from_params(AlertEventParams {
                    source: AlertSource::Scheduler,
                    kind: AlertKind::LockAcquireFailed,
                    severity: AlertSeverity::Critical,
                    task_or_job: self.name.clone(),
                    attempt: 0,
                    max_attempts: self.retry_policy.max_attempts.max(1),
                    message: format!("Failed to acquire schedule execution lock: {err}"),
                    traceparent: Some(trace_ctx.to_traceparent()),
                }))
                .await;
                return Err(err);
            }
        };

        let Some(exec_token) = exec_token else {
            if let Some((ref slot_key, ref slot_token)) = slot_lock {
                self.release_lock_with_alert(&*driver, slot_key, slot_token, "slot", &trace_ctx)
                    .await;
            }
            self.record_skip(
                run_id,
                ScheduleRunStatus::SkippedLock,
                "previous execution still active on another cluster node",
                &trace_ctx,
                &baggage,
            )
            .await;
            tracing::info!(
                task = %self.name,
                "task execution skipped: previous execution still active on another cluster node"
            );
            return Ok(false);
        };

        // Renew execution lock while task is running so long jobs never lose mutual exclusion.
        let (hb_stop_tx, mut hb_stop_rx) = tokio::sync::watch::channel(false);
        let (lock_lost_tx, mut lock_lost_rx) = tokio::sync::watch::channel(false);
        let hb_driver = driver.clone();
        let hb_key = exec_key.clone();
        let hb_token = exec_token.clone();
        let hb_ttl = self.lock_ttl;
        let hb_interval = (self.lock_ttl / 3).max(Duration::from_millis(20));
        let hb_task_name = self.name.clone();
        let hb_sinks = self.alert_sinks.clone();
        let hb_tp = trace_ctx.to_traceparent();
        let max_attempts = self.retry_policy.max_attempts.max(1);
        let hb_handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = sleep(hb_interval) => {
                        match hb_driver.extend_with_token(&hb_key, &hb_token, hb_ttl).await {
                            Ok(true) => {}
                            Ok(false) => {
                                let ev = AlertEvent::from_params(AlertEventParams {
                                    source: AlertSource::Scheduler,
                                    kind: AlertKind::LockExtendFailed,
                                    severity: AlertSeverity::Critical,
                                    task_or_job: hb_task_name.clone(),
                                    attempt: 1,
                                    max_attempts,
                                    message: "Scheduled task distributed lock lost or expired during execution".into(),
                                    traceparent: Some(hb_tp.clone()),
                                });
                                dispatch_alerts(&hb_sinks, &ev).await;
                                let _ = lock_lost_tx.send(true);
                                break;
                            }
                            Err(err) => {
                                let ev = AlertEvent::from_params(AlertEventParams {
                                    source: AlertSource::Scheduler,
                                    kind: AlertKind::LockExtendFailed,
                                    severity: AlertSeverity::Warning,
                                    task_or_job: hb_task_name.clone(),
                                    attempt: 1,
                                    max_attempts,
                                    message: format!("Failed to renew distributed schedule lock: {err}"),
                                    traceparent: Some(hb_tp.clone()),
                                });
                                dispatch_alerts(&hb_sinks, &ev).await;
                                let _ = lock_lost_tx.send(true);
                                break;
                            }
                        }
                    }
                    _ = hb_stop_rx.changed() => break,
                }
            }
        });

        struct AbortOnDrop(Option<tokio::task::JoinHandle<()>>);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                if let Some(h) = self.0.take() {
                    h.abort();
                }
            }
        }
        let mut hb_guard = AbortOnDrop(Some(hb_handle));

        let trace_for_release = trace_ctx.clone();
        let task_name = self.name.clone();
        let lock_lost_started_at = current_timestamp_ms();
        let mut aborted_lock_lost = false;
        let res = tokio::select! {
            r = self.execute_job(current_minute, run_id, trace_ctx, baggage, mode) => r,
            _ = lock_lost_rx.wait_for(|&lost| lost) => {
                aborted_lock_lost = true;
                let err_msg = format!("Scheduled task '{task_name}' aborted after losing distributed lock");
                tracing::error!(task = %task_name, "Aborting scheduled task because distributed exec lock was lost");
                Err(SyathirError::Conflict(err_msg))
            }
        };
        if aborted_lock_lost {
            let now_ms = current_timestamp_ms();
            let err_msg =
                format!("Scheduled task '{task_name}' aborted after losing distributed lock");
            self.save_run(ScheduleRunRecord {
                run_id: run_id.to_string(),
                task_name: task_name.clone(),
                attempt: 1,
                max_attempts: self.retry_policy.max_attempts.max(1),
                status: ScheduleRunStatus::Failed,
                started_at_ms: lock_lost_started_at,
                finished_at_ms: Some(now_ms),
                duration_ms: Some(now_ms.saturating_sub(lock_lost_started_at).max(0)),
                error: Some(err_msg),
                node_id: self.resolved_node_id(),
                traceparent: Some(trace_for_release.to_traceparent()),
                baggage: None,
            })
            .await;
        }

        let _ = hb_stop_tx.send(true);
        if let Some(h) = hb_guard.0.take() {
            let _ = h.await;
        }
        self.release_lock_with_alert(&*driver, &exec_key, &exec_token, "exec", &trace_for_release)
            .await;
        res
    }

    async fn release_lock_with_alert(
        &self,
        driver: &dyn ScheduleLockDriver,
        key: &str,
        token: &str,
        role: &str,
        trace_ctx: &W3cTraceContext,
    ) {
        if let Err(rel_err) = driver.release_with_token(key, token).await {
            let msg = format!("Failed to release schedule {role} lock '{key}': {rel_err}");
            tracing::warn!(
                task = %self.name,
                lock_role = %role,
                lock_key = %key,
                error = %rel_err,
                "Failed to release schedule lock"
            );
            self.emit_alert(AlertEvent::from_params(AlertEventParams {
                source: AlertSource::Scheduler,
                kind: AlertKind::LockReleaseFailed,
                severity: AlertSeverity::Warning,
                task_or_job: self.name.clone(),
                attempt: 0,
                max_attempts: self.retry_policy.max_attempts.max(1),
                message: msg,
                traceparent: Some(trace_ctx.to_traceparent()),
            }))
            .await;
        }
    }

    async fn execute_job(
        &self,
        current_minute: i64,
        run_id: &str,
        trace_ctx: W3cTraceContext,
        baggage: W3cBaggage,
        mode: FireMode,
    ) -> Result<bool> {
        if self.without_overlapping {
            let Ok(_guard) = self.running.try_lock() else {
                if mode == FireMode::Scheduled {
                    if let Trigger::Cron(ref expr) = self.trigger {
                        if is_sub_minute_cron(expr) {
                            *self.last_run_second.write().await = Some(current_minute);
                        } else {
                            *self.last_run_minute.write().await = Some(current_minute);
                        }
                    }
                }
                tracing::warn!(task = %self.name, "task execution skipped: previous run still active");
                self.record_skip(
                    run_id,
                    ScheduleRunStatus::SkippedOverlap,
                    "previous run still active in process",
                    &trace_ctx,
                    &baggage,
                )
                .await;
                if self.alert_on_overlap {
                    self.emit_alert(AlertEvent::from_params(AlertEventParams {
                        source: AlertSource::Scheduler,
                        kind: AlertKind::OverlapSkipped,
                        severity: AlertSeverity::Warning,
                        task_or_job: self.name.clone(),
                        attempt: 0,
                        max_attempts: self.retry_policy.max_attempts.max(1),
                        message: "Task skipped due to overlapping execution".into(),
                        traceparent: Some(trace_ctx.to_traceparent()),
                    }))
                    .await;
                }
                return Ok(false);
            };
            return self
                .run_with_retry_and_history(current_minute, run_id, trace_ctx, baggage, mode)
                .await;
        }

        self.run_with_retry_and_history(current_minute, run_id, trace_ctx, baggage, mode)
            .await
    }

    async fn run_with_retry_and_history(
        &self,
        current_minute: i64,
        run_id: &str,
        trace_ctx: W3cTraceContext,
        baggage: W3cBaggage,
        mode: FireMode,
    ) -> Result<bool> {
        if mode == FireMode::Scheduled {
            if let Trigger::Cron(ref expr) = self.trigger {
                if is_sub_minute_cron(expr) {
                    *self.last_run_second.write().await = Some(current_minute);
                } else {
                    *self.last_run_minute.write().await = Some(current_minute);
                }
            }
            *self.last_run_instant.write().await = Some(Instant::now());
        }

        let (success_hook, failure_hook) = (self.on_success.clone(), self.on_failure.clone());
        let max_attempts = self.retry_policy.max_attempts.max(1);
        let baggage_str = if baggage.is_empty() {
            None
        } else {
            Some(baggage.to_header_value())
        };

        for attempt in 1..=max_attempts {
            let attempt_ctx = if attempt == 1 {
                trace_ctx.clone()
            } else {
                trace_ctx.child()
            };
            let tp = attempt_ctx.to_traceparent();
            let started_at_ms = current_timestamp_ms();
            let timer = Instant::now();

            self.save_run(ScheduleRunRecord {
                run_id: run_id.to_string(),
                task_name: self.name.clone(),
                attempt,
                max_attempts,
                status: ScheduleRunStatus::Running,
                started_at_ms,
                finished_at_ms: None,
                duration_ms: None,
                error: None,
                node_id: self.resolved_node_id(),
                traceparent: Some(tp.clone()),
                baggage: baggage_str.clone(),
            })
            .await;

            let span = tracing::info_span!(
                "schedule.task",
                task = %self.name,
                run_id = %run_id,
                attempt,
                max_attempts,
                trace_id = %attempt_ctx.trace_id(),
                span_id = %attempt_ctx.span_id(),
            );

            let fut = with_trace_context(attempt_ctx, baggage.clone(), || async {
                let inner = CatchUnwindFuture((self.job)());
                match self.timeout {
                    Some(dur) => match tokio::time::timeout(dur, inner).await {
                        Ok(Ok(res)) => res,
                        Ok(Err(panic_payload)) => Err(SyathirError::Internal(
                            format_panic_payload(&*panic_payload, &format!("Task '{}'", self.name)),
                        )),
                        Err(_) => Err(SyathirError::Timeout(format!(
                            "Scheduled task '{}' timed out after {dur:?}",
                            self.name
                        ))),
                    },
                    None => match inner.await {
                        Ok(res) => res,
                        Err(panic_payload) => Err(SyathirError::Internal(format_panic_payload(
                            &*panic_payload,
                            &format!("Task '{}'", self.name),
                        ))),
                    },
                }
            })
            .instrument(span);

            match fut.await {
                Ok(()) => {
                    let finished_at_ms = current_timestamp_ms();
                    self.consecutive_failures.store(0, Ordering::Release);
                    self.save_run(ScheduleRunRecord {
                        run_id: run_id.to_string(),
                        task_name: self.name.clone(),
                        attempt,
                        max_attempts,
                        status: ScheduleRunStatus::Succeeded,
                        started_at_ms,
                        finished_at_ms: Some(finished_at_ms),
                        duration_ms: Some(timer.elapsed().as_millis() as i64),
                        error: None,
                        node_id: self.resolved_node_id(),
                        traceparent: Some(tp),
                        baggage: baggage_str.clone(),
                    })
                    .await;
                    if let Some(hook) = success_hook {
                        hook().await;
                    }
                    return Ok(true);
                }
                Err(err) => {
                    let finished_at_ms = current_timestamp_ms();
                    let duration_ms = timer.elapsed().as_millis() as i64;
                    let err_msg = err.to_string();

                    if self.retry_policy.should_retry(&err, attempt) {
                        self.save_run(ScheduleRunRecord {
                            run_id: run_id.to_string(),
                            task_name: self.name.clone(),
                            attempt,
                            max_attempts,
                            status: ScheduleRunStatus::Retrying,
                            started_at_ms,
                            finished_at_ms: Some(finished_at_ms),
                            duration_ms: Some(duration_ms),
                            error: Some(err_msg.clone()),
                            node_id: self.resolved_node_id(),
                            traceparent: Some(tp.clone()),
                            baggage: baggage_str.clone(),
                        })
                        .await;
                        let delay = self.retry_policy.delay_for_attempt(attempt);
                        tracing::warn!(
                            task = %self.name,
                            run_id = %run_id,
                            attempt,
                            max_attempts,
                            ?delay,
                            error = %err_msg,
                            "Scheduled task attempt failed; retrying"
                        );
                        if !delay.is_zero() {
                            sleep(delay).await;
                        }
                        continue;
                    }

                    // Retries exhausted or error is non-retryable -> Dead-letter + Alert
                    let consecutive = self.consecutive_failures.fetch_add(1, Ordering::AcqRel) + 1;
                    self.save_run(ScheduleRunRecord {
                        run_id: run_id.to_string(),
                        task_name: self.name.clone(),
                        attempt,
                        max_attempts,
                        status: ScheduleRunStatus::DeadLettered,
                        started_at_ms,
                        finished_at_ms: Some(finished_at_ms),
                        duration_ms: Some(duration_ms),
                        error: Some(err_msg.clone()),
                        node_id: self.resolved_node_id(),
                        traceparent: Some(tp.clone()),
                        baggage: baggage_str.clone(),
                    })
                    .await;

                    if let Some(ref store) = self.store {
                        let entry = ScheduleDeadLetter {
                            id: format!("sdlq-{}", uuid::Uuid::new_v4()),
                            task_name: self.name.clone(),
                            trigger_desc: self.trigger.describe(),
                            attempts: attempt,
                            max_attempts,
                            last_error: err_msg.clone(),
                            failed_at_ms: finished_at_ms,
                            traceparent: Some(tp.clone()),
                            baggage: baggage_str.clone(),
                            replayed_at_ms: None,
                        };
                        if let Err(dlq_err) = store.record_dead_letter(&entry).await {
                            tracing::error!(task = %self.name, error = %dlq_err, "Failed to persist schedule dead letter");
                        }
                    }

                    self.emit_alert(AlertEvent::from_params(AlertEventParams {
                        source: AlertSource::Scheduler,
                        kind: AlertKind::TaskDeadLettered,
                        severity: AlertSeverity::Critical,
                        task_or_job: self.name.clone(),
                        attempt,
                        max_attempts,
                        message: err_msg.clone(),
                        traceparent: Some(tp.clone()),
                    }))
                    .await;

                    if let Some(threshold) = self.alert_after_consecutive_failures {
                        if consecutive >= threshold {
                            self.emit_alert(AlertEvent::from_params(AlertEventParams {
                                source: AlertSource::Scheduler,
                                kind: AlertKind::ConsecutiveFailures { count: consecutive },
                                severity: AlertSeverity::Critical,
                                task_or_job: self.name.clone(),
                                attempt,
                                max_attempts,
                                message: format!(
                                    "Task failed {consecutive} consecutive execution(s): {err_msg}"
                                ),
                                traceparent: Some(tp),
                            }))
                            .await;
                        }
                    }

                    if let Some(hook) = failure_hook {
                        hook(err_msg).await;
                    }
                    return Err(err);
                }
            }
        }

        unreachable!("retry loop returns on success or terminal failure")
    }

    async fn save_run(&self, record: ScheduleRunRecord) {
        if let Some(ref store) = self.store {
            if let Err(err) = store.record_run(&record).await {
                tracing::error!(task = %self.name, error = %err, "Failed to record schedule run");
            }
        }
    }

    async fn record_skip(
        &self,
        run_id: &str,
        status: ScheduleRunStatus,
        reason: &str,
        trace_ctx: &W3cTraceContext,
        baggage: &W3cBaggage,
    ) {
        let now_ms = current_timestamp_ms();
        let baggage_str = if baggage.is_empty() {
            None
        } else {
            Some(baggage.to_header_value())
        };
        self.save_run(ScheduleRunRecord {
            run_id: run_id.to_string(),
            task_name: self.name.clone(),
            attempt: 0,
            max_attempts: self.retry_policy.max_attempts.max(1),
            status,
            started_at_ms: now_ms,
            finished_at_ms: Some(now_ms),
            duration_ms: Some(0),
            error: Some(reason.to_string()),
            node_id: self.resolved_node_id(),
            traceparent: Some(trace_ctx.to_traceparent()),
            baggage: baggage_str,
        })
        .await;
    }

    async fn emit_alert(&self, event: AlertEvent) {
        dispatch_alerts(&self.alert_sinks, &event).await;
    }
}

mod runner;
pub use runner::*;

#[cfg(test)]
mod tests;
