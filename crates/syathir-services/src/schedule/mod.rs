use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::Local;
use cron::Schedule as CronSchedule;
use syathir_core::{Result, SyathirError};
use tokio::sync::{Mutex, RwLock};
use tokio::time::sleep;

pub type BoxFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

pub type JobFn = Arc<dyn Fn() -> BoxFuture + Send + Sync>;

pub type HookFuture = Pin<Box<dyn Future<Output = ()> + Send>>;
pub type HookFn = Arc<dyn Fn() -> HookFuture + Send + Sync>;
pub type ErrorHookFn = Arc<dyn Fn(String) -> HookFuture + Send + Sync>;

mod locks;
pub use locks::{InMemoryScheduleLockDriver, ScheduleLockDriver};
#[cfg(feature = "redis-schedule")]
pub use locks::RedisScheduleLockDriver;
#[cfg(feature = "database-schedule")]
pub use locks::{DatabaseScheduleLockDriver, DEFAULT_SCHEDULE_LOCKS_TABLE};

#[derive(Clone)]
pub enum Trigger {

    Cron(String),
    Every(Duration),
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
    lock_driver: Option<Arc<dyn ScheduleLockDriver>>,
    running: Arc<Mutex<()>>,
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

impl Task {
    pub fn cron(name: impl Into<String>, expr: impl Into<String>, job: JobFn) -> Self {
        Self {
            name: name.into(),
            trigger: Trigger::Cron(expr.into()),
            job,
            without_overlapping: false,
            on_one_server: false,
            lock_ttl: Duration::from_secs(300),
            timezone_offset_secs: None,
            lock_driver: None,
            running: Arc::new(Mutex::new(())),
            last_run_instant: Arc::new(RwLock::new(None)),
            last_run_minute: Arc::new(RwLock::new(None)),
            on_success: None,
            on_failure: None,
        }
    }

    pub fn every(name: impl Into<String>, every: Duration, job: JobFn) -> Self {
        Self {
            name: name.into(),
            trigger: Trigger::Every(every),
            job,
            without_overlapping: false,
            on_one_server: false,
            lock_ttl: Duration::from_secs(300),
            timezone_offset_secs: None,
            lock_driver: None,
            running: Arc::new(Mutex::new(())),
            last_run_instant: Arc::new(RwLock::new(None)),
            last_run_minute: Arc::new(RwLock::new(None)),
            on_success: None,
            on_failure: None,
        }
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

        if self.on_one_server {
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

            if !driver.acquire(&slot_key, slot_ttl).await? {
                if let Trigger::Cron(_) = self.trigger {
                    *self.last_run_minute.write().await = Some(current_minute);
                }
                *self.last_run_instant.write().await = Some(Instant::now());
                tracing::info!(
                    task = %self.name,
                    "task execution skipped: time slot already claimed by another cluster node"
                );
                return Ok(false);
            }

            let exec_key = format!("schedule:exec:{}", self.name);
            if !driver.acquire(&exec_key, self.lock_ttl).await? {
                let _ = driver.release(&slot_key).await;
                tracing::info!(
                    task = %self.name,
                    "task execution skipped: previous execution still active on another cluster node"
                );
                return Ok(false);
            }

            let res = self.execute_job(current_minute).await;
            let _ = driver.release(&exec_key).await;

            return res;
        }

        self.execute_job(current_minute).await
    }

    async fn execute_job(&self, current_minute: i64) -> Result<bool> {
        let (success_hook, failure_hook) = (self.on_success.clone(), self.on_failure.clone());
        if self.without_overlapping {
            let Ok(_guard) = self.running.try_lock() else {
                tracing::warn!(task = %self.name, "task execution skipped: previous run still active");
                return Ok(false);
            };
            if let Trigger::Cron(_) = self.trigger {
                *self.last_run_minute.write().await = Some(current_minute);
            }
            *self.last_run_instant.write().await = Some(Instant::now());
            match (self.job)().await {
                Ok(()) => {
                    if let Some(hook) = success_hook {
                        hook().await;
                    }
                    Ok(true)
                }
                Err(e) => {
                    if let Some(hook) = failure_hook {
                        hook(e.to_string()).await;
                    }
                    Err(e)
                }
            }
        } else {
            if let Trigger::Cron(_) = self.trigger {
                *self.last_run_minute.write().await = Some(current_minute);
            }
            *self.last_run_instant.write().await = Some(Instant::now());
            match (self.job)().await {
                Ok(()) => {
                    if let Some(hook) = success_hook {
                        hook().await;
                    }
                    Ok(true)
                }
                Err(e) => {
                    if let Some(hook) = failure_hook {
                        hook(e.to_string()).await;
                    }
                    Err(e)
                }
            }
        }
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

#[derive(Default, Clone)]
pub struct Schedule {
    tasks: Vec<Task>,
    lock_driver: Option<Arc<dyn ScheduleLockDriver>>,
}

impl Schedule {
    pub fn new() -> Self {
        Self::default()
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

    pub fn task(mut self, mut task: Task) -> Self {
        if task.lock_driver.is_none() && self.lock_driver.is_some() {
            task.lock_driver = self.lock_driver.clone();
        }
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
            .map(|t| {
                let trig = match &t.trigger {
                    Trigger::Cron(c) => format!("cron:{c}"),
                    Trigger::Every(d) => format!("every:{}s", d.as_secs()),
                };
                (t.name.clone(), trig)
            })
            .collect()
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
        use chrono::Timelike;

        loop {
            if self.tasks.is_empty() {
                sleep(DEFAULT_EMPTY_SCHEDULE_INTERVAL).await;
                continue;
            }

            let mut min_wait = DEFAULT_MAX_SCHEDULE_INTERVAL;
            for task in &self.tasks {
                match task.is_due().await {
                    Ok(true) => {
                        let task_clone = task.clone();
                        tokio::spawn(async move {
                            if let Err(err) = task_clone.fire().await {
                                tracing::error!(task = %task_clone.name, error = %err, "Scheduled task execution failed");
                            }
                        });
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
            sleep(min_wait).await;
        }
    }
}

fn get_or_parse_cron_schedule(expr: &str) -> Result<CronSchedule> {
    use std::sync::RwLock;
    static CACHE: std::sync::OnceLock<RwLock<std::collections::HashMap<String, CronSchedule>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| RwLock::new(std::collections::HashMap::new()));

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
