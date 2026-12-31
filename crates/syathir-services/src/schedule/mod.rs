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
}

mod exec;

mod runner;
pub use runner::*;

#[cfg(test)]
mod tests;
