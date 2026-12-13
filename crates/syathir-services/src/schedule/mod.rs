use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::Local;
use cron::Schedule as CronSchedule;
use syathir_core::{
    current_timestamp_ms, with_trace_context, Result, SyathirError, W3cBaggage, W3cTraceContext,
};
use tokio::sync::{Mutex, RwLock};
use tokio::task::JoinSet;
use tokio::time::sleep;
use tracing::Instrument;

use crate::alerts::{dispatch_alerts, AlertEventParams};
use crate::retry::{format_panic_payload, CatchUnwindFuture};

pub use crate::alerts::{
    AlertEvent, AlertKind, AlertSeverity, AlertSource, CallbackAlertSink, InMemoryAlertSink,
    ScheduleAlertSink, TracingAlertSink,
};
#[cfg(feature = "http-client")]
pub use crate::alerts::WebhookAlertSink;
#[cfg(feature = "notify")]
pub use crate::alerts::NotifierAlertSink;
pub use crate::retry::{BackoffStrategy, RetryCondition, RetryPolicy};

pub type BoxFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;
pub type JobFn = Arc<dyn Fn() -> BoxFuture + Send + Sync>;

pub type HookFuture = Pin<Box<dyn Future<Output = ()> + Send>>;
pub type HookFn = Arc<dyn Fn() -> HookFuture + Send + Sync>;
pub type ErrorHookFn = Arc<dyn Fn(String) -> HookFuture + Send + Sync>;

mod locks;
pub mod store;

pub use locks::{InMemoryScheduleLockDriver, ScheduleLockDriver};
#[cfg(feature = "redis-schedule")]
pub use locks::RedisScheduleLockDriver;
#[cfg(feature = "database-schedule")]
pub use locks::{DatabaseScheduleLockDriver, DEFAULT_SCHEDULE_LOCKS_TABLE};

pub use store::{
    InMemoryScheduleStore, ScheduleDeadLetter, ScheduleRunRecord, ScheduleRunStatus, ScheduleStore,
};
#[cfg(feature = "database-schedule")]
pub use store::{
    DatabaseScheduleStore, DEFAULT_SCHEDULE_DEAD_LETTERS_TABLE, DEFAULT_SCHEDULE_RUNS_TABLE,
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
    node_id: String,
    running: Arc<Mutex<()>>,
    dispatched: Arc<AtomicBool>,
    consecutive_failures: Arc<AtomicU32>,
    last_run_instant: Arc<RwLock<Option<Instant>>>,
    last_run_minute: Arc<RwLock<Option<i64>>>,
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

impl Task {
    fn base(name: impl Into<String>, trigger: Trigger, job: JobFn) -> Self {
        Self {
            name: name.into(),
            trigger,
            job,
            without_overlapping: false,
            on_one_server: false,
            lock_ttl: Duration::from_secs(300),
            timezone_offset_secs: None,
            retry_policy: RetryPolicy::no_retry(),
            timeout: None,
            alert_after_consecutive_failures: None,
            alert_on_overlap: false,
            lock_driver: None,
            store: None,
            alert_sinks: Vec::new(),
            node_id: default_node_id(),
            running: Arc::new(Mutex::new(())),
            dispatched: Arc::new(AtomicBool::new(false)),
            consecutive_failures: Arc::new(AtomicU32::new(0)),
            last_run_instant: Arc::new(RwLock::new(None)),
            last_run_minute: Arc::new(RwLock::new(None)),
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
        self.node_id = node_id.into();
        self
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

    fn current_minute(&self) -> i64 {
        match self.timezone_offset_secs {
            Some(offset) => (chrono::Utc::now().timestamp() + offset as i64) / 60,
            None => {
                use chrono::Offset;
                let now = Local::now();
                (now.timestamp() + now.offset().fix().local_minus_utc() as i64) / 60
            }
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
                let current_minute = self.current_minute();
                let last = *self.last_run_minute.read().await;
                if last == Some(current_minute) {
                    return Ok(false);
                }
                cron_matches_current_minute(expr, self.timezone_offset_secs)
            }
        }
    }

    pub async fn fire(&self) -> Result<bool> {
        let current_minute = self.current_minute();
        if let Trigger::Cron(_) = self.trigger {
            if *self.last_run_minute.read().await == Some(current_minute) {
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
                .fire_distributed(current_minute, &run_id, trace_ctx, baggage)
                .await;
        }

        self.execute_job(current_minute, &run_id, trace_ctx, baggage)
            .await
    }

    async fn fire_distributed(
        &self,
        current_minute: i64,
        run_id: &str,
        trace_ctx: W3cTraceContext,
        baggage: W3cBaggage,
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

        let (slot_key, slot_ttl) = match &self.trigger {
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

        let slot_acquired = match driver.acquire(&slot_key, slot_ttl).await {
            Ok(ok) => ok,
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

        if !slot_acquired {
            if let Trigger::Cron(_) = self.trigger {
                *self.last_run_minute.write().await = Some(current_minute);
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
        }

        let exec_key = format!("schedule:exec:{}", self.name);
        let exec_acquired = match driver.acquire(&exec_key, self.lock_ttl).await {
            Ok(ok) => ok,
            Err(err) => {
                self.release_lock_with_alert(&*driver, &slot_key, "slot", &trace_ctx)
                    .await;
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

        if !exec_acquired {
            self.release_lock_with_alert(&*driver, &slot_key, "slot", &trace_ctx)
                .await;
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
        }

        // Renew execution lock while task is running so long jobs never lose mutual exclusion.
        let (hb_stop_tx, mut hb_stop_rx) = tokio::sync::watch::channel(false);
        let lock_lost = Arc::new(tokio::sync::Notify::new());
        let lock_lost_tx = lock_lost.clone();
        let hb_driver = driver.clone();
        let hb_key = exec_key.clone();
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
                        match hb_driver.extend(&hb_key, hb_ttl).await {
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
                                lock_lost_tx.notify_waiters();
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
        let res = tokio::select! {
            r = self.execute_job(current_minute, run_id, trace_ctx, baggage) => r,
            _ = lock_lost.notified() => {
                tracing::error!(task = %task_name, "Aborting scheduled task because distributed exec lock was lost");
                Err(SyathirError::Conflict(format!("Scheduled task '{task_name}' aborted after losing distributed lock")))
            }
        };

        let _ = hb_stop_tx.send(true);
        if let Some(h) = hb_guard.0.take() {
            let _ = h.await;
        }
        self.release_lock_with_alert(&*driver, &exec_key, "exec", &trace_for_release)
            .await;
        res
    }

    async fn release_lock_with_alert(
        &self,
        driver: &dyn ScheduleLockDriver,
        key: &str,
        role: &str,
        trace_ctx: &W3cTraceContext,
    ) {
        if let Err(rel_err) = driver.release(key).await {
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
    ) -> Result<bool> {
        if self.without_overlapping {
            let Ok(_guard) = self.running.try_lock() else {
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
                .run_with_retry_and_history(current_minute, run_id, trace_ctx, baggage)
                .await;
        }

        self.run_with_retry_and_history(current_minute, run_id, trace_ctx, baggage)
            .await
    }

    async fn run_with_retry_and_history(
        &self,
        current_minute: i64,
        run_id: &str,
        trace_ctx: W3cTraceContext,
        baggage: W3cBaggage,
    ) -> Result<bool> {
        if let Trigger::Cron(_) = self.trigger {
            *self.last_run_minute.write().await = Some(current_minute);
        }
        *self.last_run_instant.write().await = Some(Instant::now());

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
                node_id: self.node_id.clone(),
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
                        Err(panic_payload) => Err(SyathirError::Internal(
                            format_panic_payload(&*panic_payload, &format!("Task '{}'", self.name)),
                        )),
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
                        node_id: self.node_id.clone(),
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
                            node_id: self.node_id.clone(),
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
                        node_id: self.node_id.clone(),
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
                                message: format!("Task failed {consecutive} consecutive execution(s): {err_msg}"),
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
            node_id: self.node_id.clone(),
            traceparent: Some(trace_ctx.to_traceparent()),
            baggage: baggage_str,
        })
        .await;
    }

    async fn emit_alert(&self, event: AlertEvent) {
        dispatch_alerts(&self.alert_sinks, &event).await;
    }
}

pub fn job<F, Fut>(f: F) -> JobFn
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    Arc::new(move || Box::pin(f()))
}

pub const DEFAULT_EMPTY_SCHEDULE_INTERVAL: Duration = Duration::from_secs(10);
pub const DEFAULT_MAX_SCHEDULE_INTERVAL: Duration = Duration::from_secs(60);
pub const DEFAULT_SCHEDULE_DRAIN_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct Schedule {
    tasks: Vec<Task>,
    lock_driver: Option<Arc<dyn ScheduleLockDriver>>,
    store: Option<Arc<dyn ScheduleStore>>,
    alert_sinks: Vec<Arc<dyn ScheduleAlertSink>>,
    node_id: String,
    drain_timeout: Duration,
    empty_interval: Duration,
    max_interval: Duration,
}

impl Default for Schedule {
    fn default() -> Self {
        Self::new()
    }
}

impl Schedule {
    pub fn new() -> Self {
        Self {
            tasks: Vec::new(),
            lock_driver: None,
            store: None,
            alert_sinks: Vec::new(),
            node_id: default_node_id(),
            drain_timeout: DEFAULT_SCHEDULE_DRAIN_TIMEOUT,
            empty_interval: DEFAULT_EMPTY_SCHEDULE_INTERVAL,
            max_interval: DEFAULT_MAX_SCHEDULE_INTERVAL,
        }
    }

    pub fn with_lock_driver(mut self, driver: Arc<dyn ScheduleLockDriver>) -> Self {
        self.lock_driver = Some(driver.clone());
        for task in &mut self.tasks {
            if task.lock_driver.is_none() {
                task.lock_driver = Some(driver.clone());
            }
        }
        self
    }

    pub fn with_store(mut self, store: Arc<dyn ScheduleStore>) -> Self {
        self.store = Some(store.clone());
        for task in &mut self.tasks {
            if task.store.is_none() {
                task.store = Some(store.clone());
            }
        }
        self
    }

    pub fn with_alert_sink(mut self, sink: Arc<dyn ScheduleAlertSink>) -> Self {
        self.alert_sinks.push(sink.clone());
        for task in &mut self.tasks {
            task.alert_sinks.push(sink.clone());
        }
        self
    }

    pub fn with_node_id(mut self, node_id: impl Into<String>) -> Self {
        let node = node_id.into();
        self.node_id = node.clone();
        for task in &mut self.tasks {
            task.node_id = node.clone();
        }
        self
    }

    pub fn with_drain_timeout(mut self, timeout: Duration) -> Self {
        self.drain_timeout = timeout;
        self
    }

    pub fn with_empty_interval(mut self, interval: Duration) -> Self {
        self.empty_interval = interval.max(Duration::from_millis(50));
        self
    }

    pub fn with_max_interval(mut self, interval: Duration) -> Self {
        self.max_interval = interval.max(Duration::from_millis(50));
        self
    }

    pub fn store(&self) -> Option<&Arc<dyn ScheduleStore>> {
        self.store.as_ref()
    }

    pub fn alert_sinks(&self) -> &[Arc<dyn ScheduleAlertSink>] {
        &self.alert_sinks
    }

    pub fn task(mut self, mut task: Task) -> Self {
        if task.lock_driver.is_none() {
            if let Some(ref driver) = self.lock_driver {
                task.lock_driver = Some(driver.clone());
            }
        }
        if task.store.is_none() {
            if let Some(ref store) = self.store {
                task.store = Some(store.clone());
            }
        }
        for sink in &self.alert_sinks {
            task.alert_sinks.push(sink.clone());
        }
        task.node_id = self.node_id.clone();
        self.tasks.push(task);
        self
    }

    pub fn every_minute(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::every_minute(name, job))
    }

    pub fn hourly(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::hourly(name, job))
    }

    pub fn daily(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::daily(name, job))
    }

    pub fn daily_at(self, name: impl Into<String>, hour: u32, minute: u32, job: JobFn) -> Self {
        self.task(Task::daily_at(name, hour, minute, job))
    }

    pub fn weekly(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::weekly(name, job))
    }

    pub fn monthly(self, name: impl Into<String>, job: JobFn) -> Self {
        self.task(Task::monthly(name, job))
    }

    pub fn tasks(&self) -> &[Task] {
        &self.tasks
    }

    pub fn describe(&self) -> Vec<(String, String)> {
        self.tasks
            .iter()
            .map(|t| (t.name.clone(), t.trigger.describe()))
            .collect()
    }

    /// Replays a dead-lettered scheduled task by entry ID using the registered `ScheduleStore`.
    pub async fn replay_dead_letter(&self, id: &str) -> Result<bool> {
        let Some(ref store) = self.store else {
            return Err(SyathirError::Config(
                "No ScheduleStore attached to Schedule for dead-letter replay".into(),
            ));
        };
        let Some(entry) = store.get_dead_letter(id).await? else {
            return Ok(false);
        };
        let Some(task) = self.tasks.iter().find(|t| t.name == entry.task_name) else {
            return Err(SyathirError::NotFound(format!(
                "Scheduled task '{}' is no longer registered",
                entry.task_name
            )));
        };

        let run_id = format!("replay-{}", uuid::Uuid::new_v4());
        let parent_ctx = entry
            .traceparent
            .as_deref()
            .and_then(|tp| W3cTraceContext::parse(tp, None))
            .unwrap_or_else(W3cTraceContext::new_root);
        let mut baggage = entry
            .baggage
            .as_deref()
            .map(W3cBaggage::parse)
            .unwrap_or_default();
        baggage.insert("schedule.task", &task.name);
        baggage.insert("schedule.replay_dlq_id", &entry.id);

        let ran = task
            .run_with_retry_and_history(task.current_minute(), &run_id, parent_ctx, baggage)
            .await?;
        if ran {
            let _ = store
                .mark_dead_letter_replayed(id, current_timestamp_ms())
                .await?;
        }
        Ok(ran)
    }

    pub async fn run_due(&self) -> Result<Vec<String>> {
        let mut ran = Vec::new();
        for task in &self.tasks {
            match task.is_due().await {
                Ok(true) => match task.fire().await {
                    Ok(true) => ran.push(task.name.clone()),
                    Ok(false) => {}
                    Err(err) => {
                        tracing::error!(task = %task.name, error = %err, "Scheduled task execution failed during run_due");
                    }
                },
                Ok(false) => {}
                Err(err) => {
                    tracing::error!(task = %task.name, error = %err, "Failed to evaluate schedule due state");
                }
            }
        }
        Ok(ran)
    }

    pub async fn run_all(&self) -> Result<Vec<String>> {
        let mut ran = Vec::new();
        for task in &self.tasks {
            match task.fire().await {
                Ok(true) => ran.push(task.name.clone()),
                Ok(false) => {}
                Err(err) => {
                    tracing::error!(task = %task.name, error = %err, "Scheduled task execution failed during run_all");
                }
            }
        }
        Ok(ran)
    }

    pub async fn spin_intervals(&self) -> Result<()> {
        self.run_until(std::future::pending::<()>()).await
    }

    /// Runs the scheduler loop until `shutdown` resolves, then drains active tasks up to `drain_timeout`.
    pub async fn run_until<F>(&self, shutdown: F) -> Result<()>
    where
        F: Future<Output = ()> + Send,
    {
        use chrono::Timelike;

        let mut in_flight: JoinSet<()> = JoinSet::new();
        tokio::pin!(shutdown);

        loop {
            while let Some(res) = in_flight.try_join_next() {
                if let Err(join_err) = res {
                    tracing::error!(error = %join_err, "Scheduled task runner panicked");
                }
            }

            if self.tasks.is_empty() {
                tokio::select! {
                    _ = &mut shutdown => break,
                    _ = sleep(self.empty_interval) => continue,
                }
            }

            let mut min_wait = self.max_interval;
            for task in &self.tasks {
                match task.is_due().await {
                    Ok(true) => {
                        if task
                            .dispatched
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                        {
                            if let Trigger::Every(_) = task.trigger {
                                *task.last_run_instant.write().await = Some(Instant::now());
                            }
                            let task_clone = task.clone();
                            in_flight.spawn(async move {
                                let res = task_clone.fire().await;
                                task_clone.dispatched.store(false, Ordering::Release);
                                if let Err(err) = res {
                                    tracing::error!(task = %task_clone.name, error = %err, "Scheduled task execution failed");
                                }
                            });
                        }
                    }
                    Ok(false) => {}
                    Err(err) => {
                        tracing::error!(task = %task.name, error = %err, "Failed to evaluate schedule due state");
                    }
                }
                match &task.trigger {
                    Trigger::Every(d) => {
                        let remaining = match *task.last_run_instant.read().await {
                            Some(last) => d.saturating_sub(last.elapsed()),
                            None => Duration::ZERO,
                        };
                        min_wait = min_wait.min(remaining.max(Duration::from_millis(50)));
                    }
                    Trigger::Cron(_) => {
                        let now = chrono::Utc::now();
                        let secs_left = 60u64.saturating_sub(now.second() as u64).max(1);
                        min_wait = min_wait.min(Duration::from_secs(secs_left));
                    }
                }
            }

            tokio::select! {
                _ = &mut shutdown => break,
                _ = sleep(min_wait) => {}
            }
        }

        if !in_flight.is_empty() {
            let drain = self.drain_timeout;
            tracing::info!(?drain, "Scheduler shutting down; draining active tasks...");
            let _ = tokio::time::timeout(drain, async {
                while let Some(res) = in_flight.join_next().await {
                    if let Err(join_err) = res {
                        tracing::error!(error = %join_err, "Scheduled task panicked during drain");
                    }
                }
            })
            .await;
            in_flight.abort_all();
        }
        Ok(())
    }
}

fn get_or_parse_cron_schedule(expr: &str) -> Result<CronSchedule> {
    use std::sync::RwLock as StdRwLock;
    static CACHE: std::sync::OnceLock<StdRwLock<std::collections::HashMap<String, CronSchedule>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| StdRwLock::new(std::collections::HashMap::new()));

    if let Ok(read_guard) = cache.read() {
        if let Some(sched) = read_guard.get(expr) {
            return Ok(sched.clone());
        }
    }

    let with_secs = if expr.split_whitespace().count() == 5 {
        format!("0 {expr}")
    } else {
        expr.to_string()
    };
    let schedule: CronSchedule = with_secs
        .parse()
        .map_err(|e| SyathirError::Config(format!("invalid cron `{expr}`: {e}")))?;

    const MAX_CRON_CACHE_ENTRIES: usize = 1_024;
    if let Ok(mut write_guard) = cache.write() {
        if write_guard.len() >= MAX_CRON_CACHE_ENTRIES && !write_guard.contains_key(expr) {
            write_guard.clear();
        }
        write_guard.insert(expr.to_string(), schedule.clone());
    }

    Ok(schedule)
}

fn cron_matches_current_minute(expr: &str, offset_secs: Option<i32>) -> Result<bool> {
    use chrono::{Duration as ChronoDuration, Timelike};

    let schedule = get_or_parse_cron_schedule(expr)?;

    if let Some(tz) = offset_secs.and_then(chrono::FixedOffset::east_opt) {
        let now = chrono::Utc::now().with_timezone(&tz);
        let start_of_minute = now
            .with_second(0)
            .and_then(|t| t.with_nanosecond(0))
            .unwrap_or(now);
        let from = start_of_minute - ChronoDuration::seconds(1);
        let end_of_minute = start_of_minute + ChronoDuration::seconds(59);

        Ok(schedule
            .after(&from)
            .next()
            .is_some_and(|t| t <= end_of_minute))
    } else {
        let now = Local::now();
        let start_of_minute = now
            .with_second(0)
            .and_then(|t| t.with_nanosecond(0))
            .unwrap_or(now);
        let from = start_of_minute - ChronoDuration::seconds(1);
        let end_of_minute = start_of_minute + ChronoDuration::seconds(59);

        Ok(schedule
            .after(&from)
            .next()
            .is_some_and(|t| t <= end_of_minute))
    }
}

pub fn daily() -> String {
    "0 0 * * *".into()
}

pub fn daily_at(hour: u32, minute: u32) -> String {
    format!("{minute} {hour} * * *")
}

pub fn hourly() -> String {
    "0 * * * *".into()
}

pub fn every_minute() -> String {
    "* * * * *".into()
}

pub fn weekly() -> String {
    "0 0 * * 0".into()
}

pub fn monthly() -> String {
    "0 0 1 * *".into()
}

pub fn weekdays() -> String {
    "0 0 * * 1-5".into()
}

pub fn weekends() -> String {
    "0 0 * * 6,0".into()
}

#[cfg(test)]
mod tests;
